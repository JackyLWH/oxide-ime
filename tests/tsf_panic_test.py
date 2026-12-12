"""在獨立程序用真正 Windows TSF 驗證 Release DLL 嘅 panic 邊界。"""

import argparse
import ctypes as c
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

from tsf_smart_test import CANDIDATE_LIST, ESC, LEFT, ROOT, SPACE, TsfHost, t


CASES = (
    "normal", "preedit", "selected-text", "commit-before-write",
    "commit-after-write", "deferred", "key-probe", "nested-ui", "nested-preedit",
    "segments", "multiline-before", "multiline-after", "native-window",
    "cleanup-refused-once", "focus-after-write", "pending-before-panic",
    "probe-cleanup-refused", "host-changed-range",
)


def seed_document(store, text):
    store.text = list(struct.unpack(f"<{len(text)}H", text.encode("utf-16-le")))
    store.start = store.end = len(store.text)


def check_native_window(host, arm):
    host.store.layout_origin = (160, 180)
    user = c.WinDLL("user32")
    user.GetWindowTextW.argtypes = [t.PTR, c.c_wchar_p, c.c_int]
    user.IsWindowVisible.argtypes = [t.PTR]
    user.SendMessageW.argtypes = [t.PTR, t.DWORD, c.c_size_t, c.c_ssize_t]
    user.SendMessageW.restype = c.c_ssize_t
    windows = []

    @c.WINFUNCTYPE(c.c_int, t.PTR, c.c_ssize_t)
    def find_window(hwnd, _):
        title = c.create_unicode_buffer(128)
        user.GetWindowTextW(hwnd, title, len(title))
        if title.value.startswith("1. 月") and user.IsWindowVisible(hwnd):
            windows.append(hwnd)
        return True

    with host.ui(CANDIDATE_LIST) as candidates:
        t.checked("Show", t.call(candidates, 5, [t.LONG], 1))
        user.EnumThreadWindows(c.WinDLL("kernel32").GetCurrentThreadId(), find_window, 0)
        assert len(windows) == 1, windows
        arm(8)
        user.SendMessageW(windows[0], 0x000F, 0, 0)  # WM_PAINT
        assert not user.IsWindowVisible(windows[0]), "發生 panic 後候選窗仍然可見"


def exercise(dll, case):
    c.WinDLL("kernel32").SetErrorMode(0x8001)
    host = TsfHost(dll)
    arm = host.dll.OxideImeArmPanicFixture
    arm.argtypes = [t.DWORD]
    arm.restype = t.DWORD
    try:
        before = "原文"
        seed_document(host.store, before)
        host.type_keys("a")
        assert host.previews()[0] == "日"
        host.commit(before, "日", SPACE)
        before += "日"

        if case == "segments":
            host.type_keys("ba")
            host.arrow(LEFT)
            host.choose("月")
            assert host.store.content() == before + "月日" and host.previews()[0] == "月日"
            arm(2)
            host.press(SPACE)
            expected = before
        elif case in ("multiline-before", "multiline-after"):
            host.type_keys("zs")
            writes = host.store.write_count
            arm(6 if case == "multiline-before" else 7)
            host.press(SPACE)
            expected = before
            if case == "multiline-after":
                expected += "甲\n乙"
                assert host.store.wrote_payload_once(writes, "甲\n乙")
        elif case in ("selected-text", "cleanup-refused-once"):
            host.store.start = 0
            if host.store.sink:
                t.checked("Notify selection", t.call(host.store.sink, 4, []))
            arm(1)
            if case == "cleanup-refused-once":
                host.store.after_set_text = lambda: setattr(host.store, "fail_write_once", True)
            host.type_keys("b")
            expected = before
        elif case == "normal":
            host.type_keys("b")
            assert host.previews()[0] == "月"
            host.press(ESC)
            expected = before
        else:
            host.type_keys("b")
            assert host.store.content() == before + "月" and host.previews()[0] == "月"
            writes = host.store.write_count
            expected = before
            if case == "preedit":
                arm(1)
                host.type_keys("a")
            elif case == "host-changed-range":
                def host_replaces_preedit():
                    host.store.text[-2:] = [ord("外"), ord("文")]

                host.store.after_set_text = host_replaces_preedit
                arm(1)
                host.type_keys("a")
                expected += "外文"
            elif case == "commit-before-write":
                arm(2)
                host.press(SPACE)
            elif case == "commit-after-write":
                arm(3)
                host.press(SPACE)
                expected += "月"
                assert host.store.wrote_payload_once(writes, "月")
            elif case == "focus-after-write":
                focus_events = []
                def lose_focus():
                    focus_events.append(t.call(host.key_sink, 3, [t.LONG], 0))
                host.store.after_set_selection = lose_focus
                host.press(SPACE)
                expected += "月"
                assert focus_events == [t.S_OK], focus_events
                assert host.store.wrote_payload_once(writes, "月")
                t.checked("Reactivate", t.call(host.key_sink, 3, [t.LONG], 1))
            elif case == "deferred":
                host.store.defer_write_once = True
                host.store.refuse_sync_until_grant = True
                host.type_keys("a")
                host.press(SPACE)
                assert host.store.write_count == writes
                arm(1)
                host.store.grant_deferred_write()
            elif case == "pending-before-panic":
                host.store.defer_write_once = True
                host.store.refuse_sync_until_grant = True
                host.press(SPACE)
                assert host.store.write_count == writes
                arm(4)
                host.type_keys("a")
                host.store.grant_deferred_write()
                assert [n for _, n in host.store.writes[writes:]] == [0]
            elif case in ("key-probe", "probe-cleanup-refused"):
                host.store.fail_write_once = case == "probe-cleanup-refused"
                arm(4)
                host.type_keys("a")
            elif case == "native-window":
                check_native_window(host, arm)
            elif case in ("nested-ui", "nested-preedit"):
                results = []
                with host.ui(CANDIDATE_LIST) as candidates:
                    assert candidates
                    def read_candidate_during_write():
                        text = t.PTR()
                        arm(5)
                        hr = t.call(candidates, 11, [t.DWORD, t.PPTR], 0, c.byref(text))
                        if text:
                            host.oleauto.SysFreeString(text)
                        results.append(hr)
                    host.store.after_set_text = read_candidate_during_write
                    host.press(SPACE if case == "nested-ui" else ord("A"))
                assert len(results) == 1 and results[0] < 0, results
                if case == "nested-ui":
                    expected += "月"
                    assert host.store.wrote_payload_once(writes, "月")
        assert arm(0) == 0, f"{case} 未觸發預期嘅 panic"
        assert host.store.content() == expected, (case, host.store.content(), expected)
        assert not host.previews() and not host.ui_sink.active, case
        idle_writes = host.store.write_count
        assert host.event(4, SPACE) == 0
        assert host.store.write_count == idle_writes, case

        host.type_keys("o")
        assert host.previews()[0] == "人"
        host.commit(expected, "人", SPACE)
    finally:
        host.close()
    host.dll.DllCanUnloadNow.restype = t.HR
    assert host.dll.DllCanUnloadNow() == t.S_OK, f"{case} 仍有未釋放嘅 COM 物件"
    print(f"PASS　{struct.calcsize('P') * 8} 位元 TSF：{case}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dll", type=Path)
    parser.add_argument("--case", choices=CASES)
    parser.add_argument("--child", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.child:
        exercise(args.dll, args.case)
        return
    work = ROOT / "work/tsf-panic"
    work.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="host-", dir=work) as directory:
        root = Path(directory)
        output, dictionaries, settings = (
            root / "outputs", root / "data/dictionaries", root / "data/setting"
        )
        for folder in (output, dictionaries, settings):
            folder.mkdir(parents=True)
        (settings / "startup-mode.txt").write_text("zh\n", encoding="utf-8")
        (dictionaries / "cangjie3.dict.yaml").write_text(
            "---\n...\n日\ta\n月\tb\n人\to\n朋\tba\n", encoding="utf-8"
        )
        (dictionaries / "common-rank.txt").write_text("日\n月\n人\n", encoding="utf-8")
        (dictionaries / "custom.dict.yaml").write_text("---\n...\n甲\\n乙\tzs\n", encoding="utf-8")
        templates = ROOT / "assets/templates"
        shutil.copy2(templates / "jyut6ping3.chars.dict.csv.json", dictionaries)
        shutil.copytree(templates / "t2s", dictionaries / "t2s")
        dll = output / args.dll.name
        shutil.copy2(args.dll, dll)
        for case in (args.case,) if args.case else CASES:
            result = subprocess.run(
                [sys.executable, "-X", "utf8", "-B", __file__, str(dll), "--case", case, "--child"],
                timeout=30,
            )
            if result.returncode:
                raise SystemExit(f"{case}　宿主退出碼 0x{result.returncode & 0xffffffff:08x}")


if __name__ == "__main__":
    main()
