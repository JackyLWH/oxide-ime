"""用 Windows 按鍵狀態及原生 EDIT 測試 Maintenance，不讀寫系統剪貼簿。"""
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
MARKER = "__oxide_send_input_clipboard_raw__"
TEXT = "合成简体\n第二行🙂"
ALT, CTRL = 1, 2
VK_ALT, VK_CTRL = 0xA4, 0xA2
user = c.WinDLL("user32", use_last_error=True)
user.CreateWindowExW.argtypes = [w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD, c.c_int, c.c_int,
                                 c.c_int, c.c_int, w.HWND, w.HMENU, w.HINSTANCE, c.c_void_p]
user.CreateWindowExW.restype = w.HWND
user.GetForegroundWindow.restype = user.GetFocus.restype = w.HWND
for fn in ("SetForegroundWindow", "SetFocus", "DestroyWindow"):
    getattr(user, fn).argtypes = [w.HWND]
user.GetWindowTextW.argtypes = [w.HWND, w.LPWSTR, c.c_int]
user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
user.keybd_event.argtypes = [w.BYTE, w.BYTE, w.DWORD, c.c_size_t]
user.GetAsyncKeyState.restype = w.SHORT


def test_host():
    output = subprocess.check_output([
        "cargo", "build", "--release", "--offline", "--locked", "--bin", "oxide-ime-maintenance",
        "--features", "integration-fixtures", "--message-format=json",
    ], cwd=ROOT)
    return next(row["executable"] for row in map(json.loads, output.splitlines())
                if row.get("executable") and row["target"]["name"] == "oxide-ime-maintenance")


def occupied(modifiers, letter):
    if not user.RegisterHotKey(None, 78, modifiers, ord(letter)):
        if c.get_last_error() != 1409:  # ERROR_HOTKEY_ALREADY_REGISTERED
            raise c.WinError(c.get_last_error())
        return True
    assert user.UnregisterHotKey(None, 78)
    return False


def scenario(window, host, custom):
    # 同時核對 Windows 訊息及 EDIT 內容，唔靠畫面估有冇多送 Enter 或貼上。
    chars = []
    expected = ""
    held = set()

    def pump(seconds=0.12):
        until = time.monotonic() + seconds
        msg = w.MSG()
        while time.monotonic() < until:
            assert host.poll() is None, "測試執行緒已意外停止"
            while user.PeekMessageW(c.byref(msg), None, 0, 0, 1):
                if msg.hWnd == window:
                    assert msg.message != 0x302, "收到 WM_PASTE"
                    if msg.message in (0x100, 0x104):
                        assert msg.wParam != 13, "收到額外 Enter"
                    if msg.message == 0x102:
                        chars.append(msg.wParam)
                user.TranslateMessage(c.byref(msg))
                user.DispatchMessageW(c.byref(msg))
            time.sleep(0.005)

    def focus():
        for _ in range(10):
            user.SetForegroundWindow(window)
            user.SetFocus(window)
            pump()
            if user.GetForegroundWindow() == user.GetFocus() == window:
                return
        assert user.GetForegroundWindow() == user.GetFocus() == window, "測試視窗未取得焦點，停送按鍵"

    def key(vk, up=False):
        if not up:
            assert user.GetForegroundWindow() == user.GetFocus() == window, "焦點已變，停送按鍵"
            held.add(vk)
        else:
            held.discard(vk)
        user.keybd_event(vk, user.MapVirtualKeyW(vk, 0), 2 if up else 0, 0)

    def check(count=1):
        nonlocal expected
        expected += TEXT * count
        pump(0.2)
        units = b"".join(unit.to_bytes(2, "little") for unit in chars)
        content = c.create_unicode_buffer(4096)
        user.GetWindowTextW(window, content, len(content))
        assert units == expected.encode("utf-16-le"), f"WM_CHAR 應有 {len(expected.encode('utf-16-le'))//2} 個碼元，收到 {len(chars)} 個"
        assert content.value.replace("\r\n", "\n") == expected, "EDIT 內容不符"

    def once(*keys, count=1):
        for vk in keys:
            key(vk)
        pump()
        for vk in reversed(keys):
            key(vk, True)
        check(count)

    def save(row):
        stage = custom.with_suffix(".new")
        stage.write_text("---\n...\n手\ta\n" + row + "\n", encoding="utf-8")
        stage.replace(custom)
        pump(0.45)

    def close_warning():
        dialogs = []

        @c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
        def visit(hwnd, _):
            pid = w.DWORD()
            user.GetWindowThreadProcessId(hwnd, c.byref(pid))
            if pid.value == host.pid and user.IsWindowVisible(hwnd):
                dialogs.append(hwnd)
            return True

        for _ in range(30):
            user.EnumWindows(visit, 0)
            if dialogs:
                break
            pump(0.05)
        assert len(dialogs) == 1, "應該出現一次設定警告"
        user.PostMessageW(dialogs[0], 0x10, 0, 0)
        pump()
        focus()

    try:
        focus()
        save(MARKER + "\tAlt+V")
        assert not occupied(ALT, "V"), "輪詢唔應佔用全域快捷鍵"
        key(VK_ALT)
        key(ord("V"))
        check()
        for _ in range(4):
            key(ord("V"))
            pump(0.04)
        check(0)
        key(ord("V"), True)
        pump(0.08)
        key(ord("V"))
        check()
        key(ord("V"), True)
        key(VK_ALT, True)
        print("PASS Alt+V 每次分開撳只輸入一次，原文沒有多餘 Enter", flush=True)
        save(MARKER + "\tCtrl+9")
        once(VK_ALT, ord("V"), count=0)
        key(VK_CTRL)
        key(ord("9"))
        check()
        key(VK_CTRL, True)
        pump()
        key(VK_CTRL)
        check(0)
        key(ord("9"), True)
        key(VK_CTRL, True)
        pump()
        once(VK_CTRL, ord("9"))
        save(MARKER + "  Ctrl+8")
        close_warning()
        once(VK_CTRL, ord("9"))
        save(MARKER + "\tCtrl+Alt+8")
        once(VK_CTRL, VK_ALT, ord("8"))
        save("# " + MARKER + "\tCtrl+Alt+8")
        key(VK_CTRL)
        key(VK_ALT)
        key(ord("8"))
        check(0)
        key(ord("8"), True)
        key(VK_ALT, True)
        key(VK_CTRL, True)
        save(MARKER + "\tCtrl+9")
        once(VK_CTRL, ord("9"))
        save("")
        once(VK_CTRL, ord("9"), count=0)
        print("PASS 換鍵、修飾鍵重撳、格式錯誤保留舊鍵、註釋及刪行停用", flush=True)
    finally:
        for vk in held:
            user.keybd_event(vk, 0, 2, 0)


def main():
    exe = test_host()
    for modifiers, key in [(ALT, "V"), (CTRL, "9"), (CTRL | ALT, "8")]:
        assert not occupied(modifiers, key), f"測試組合已被其他程式佔用，請先釋放 {modifiers}/{key}"
    assert not any(user.GetAsyncKeyState(vk) < 0 for vk in (16, 17, 18, 91, 92)), "請先鬆開修飾鍵"
    work = ROOT / "work"
    work.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=work, prefix="hotkey-") as root:
        custom = Path(root) / "data" / "dictionaries" / "custom.dict.yaml"
        custom.parent.mkdir(parents=True)
        folder = Path(root) / "outputs"
        folder.mkdir()
        host_path = shutil.copy2(exe, folder)
        custom.write_text("---\n...\n", encoding="utf-8")
        env = os.environ.copy()
        env.pop("RUST_IME_TEST_LONG_CLIPBOARD", None)
        with subprocess.Popen([host_path, "--test-clipboard-hotkey"], env=env) as host:
            # ES_MULTILINE | ES_AUTOVSCROLL，避免到達視窗底部時 EDIT 自行捨棄換行。
            window = user.CreateWindowExW(0, "EDIT", "", 0x10C00044, 120, 120, 450, 240,
                                          None, None, None, None)
            try:
                assert window
                scenario(window, host, custom)
            finally:
                if window:
                    user.DestroyWindow(window)
                host.terminate()


if __name__ == "__main__":
    main()
