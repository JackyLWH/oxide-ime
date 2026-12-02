"""在真正的 AppContainer token 下測試 TSF；所有字典內容均為合成測試資料。"""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import struct
import sys
import time

sys.dont_write_bytecode = True
import tsf_real_store_test as t


def check(label, hr):
    if hr < 0:
        raise RuntimeError(f"{label}: {t.hr_text(hr)}")
    return hr


def main():
    dll_path, private_path, pipe_name = sys.argv[1:4]
    kernel = c.WinDLL("kernel32", use_last_error=True)
    advapi = c.WinDLL("advapi32", use_last_error=True)
    kernel.GetCurrentProcess.restype = t.PTR
    kernel.CloseHandle.argtypes = [t.PTR]
    kernel.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, t.PTR, w.DWORD, w.DWORD, t.PTR]
    kernel.CreateFileW.restype = t.PTR
    kernel.CreateNamedPipeW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.DWORD, w.DWORD, w.DWORD, w.DWORD, t.PTR]
    kernel.CreateNamedPipeW.restype = t.PTR
    kernel.OpenEventW.argtypes = [w.DWORD, w.BOOL, w.LPCWSTR]
    kernel.OpenEventW.restype = t.PTR
    kernel.GetModuleHandleW.argtypes = [w.LPCWSTR]
    kernel.GetModuleHandleW.restype = t.PTR
    kernel.ReadFile.argtypes = [t.PTR, t.PTR, w.DWORD, c.POINTER(w.DWORD), t.PTR]
    kernel.WriteFile.argtypes = [t.PTR, t.PTR, w.DWORD, c.POINTER(w.DWORD), t.PTR]
    advapi.OpenProcessToken.argtypes = [t.PTR, w.DWORD, t.PPTR]
    advapi.GetTokenInformation.argtypes = [t.PTR, w.DWORD, t.PTR, w.DWORD, c.POINTER(w.DWORD)]
    token = t.PTR()
    assert advapi.OpenProcessToken(kernel.GetCurrentProcess(), 8, c.byref(token))
    try:
        inside, used = w.DWORD(), w.DWORD()
        assert advapi.GetTokenInformation(token, 29, c.byref(inside), 4, c.byref(used)) and inside.value == 1
    finally:
        kernel.CloseHandle(token)
    invalid = t.PTR(-1).value
    ordinary_only = kernel.CreateFileW(sys.argv[5], 0x80000000, 7, None, 3, 0, None)
    if sys.argv[4] == "lpac":
        if ordinary_only != invalid:
            kernel.CloseHandle(ordinary_only)
            raise RuntimeError("LPAC 不應讀到只開放一般 AppContainer 的測試檔案")
        if c.get_last_error() != 5:
            raise RuntimeError("LPAC 隔離測試未取得拒絕存取")
    else:
        if ordinary_only == invalid:
            raise RuntimeError(f"一般 AppContainer 應可讀取測試檔案：{c.get_last_error()}")
        kernel.CloseHandle(ordinary_only)
    direct = kernel.CreateFileW(private_path, 0x80000000, 7, None, 3, 0, None)
    if direct != invalid:
        kernel.CloseHandle(direct)
        raise RuntimeError("AppContainer 不應直接讀取私人測試字典")
    if c.get_last_error() != 5:
        raise RuntimeError("私人測試字典沒有以拒絕存取的方式隔離")
    spoof = kernel.CreateNamedPipeW(pipe_name, 0x40000003, 8, 12, 4096, 4096, 0, None)
    if spoof != invalid:
        kernel.CloseHandle(spoof)
        raise RuntimeError("AppContainer 不應能夠建立字庫服務的管道實例")
    if c.get_last_error() != 5:
        raise RuntimeError("管道建立權限測試沒有取得預期的拒絕存取")
    stop_name = "Local\\" + pipe_name.rsplit("\\", 1)[-1] + "-stop"
    stop = kernel.OpenEventW(2, False, stop_name)  # EVENT_MODIFY_STATE
    if stop:
        kernel.CloseHandle(stop)
        raise RuntimeError("AppContainer 不應能夠通知字庫服務停止")
    if c.get_last_error() not in (2, 5):
        raise RuntimeError("字庫服務停止事件沒有以命名空間或存取權限隔離")

    def convert(text, expected):
        payload = text.encode("utf-8")
        short_length = len(payload) if len(payload) <= 0xffff else 0
        request = struct.pack("<4sBBH", b"RI01", 0, 5, short_length)
        if not short_length:
            request += struct.pack("<I", len(payload))
        return clipboard_request(request + payload, 1, expected.encode("utf-8"))

    def clipboard_request(request, expected_count, expected_text=None, expected_status=0):
        pipe = kernel.CreateFileW(pipe_name, 0x00120003, 0, None, 3, 0, None)
        if pipe == invalid:
            raise c.WinError(c.get_last_error())
        try:
            offset = 0
            while offset < len(request):
                chunk = c.create_string_buffer(request[offset:])
                written = w.DWORD()
                if not kernel.WriteFile(pipe, chunk, len(request) - offset, c.byref(written), None) or not written.value:
                    raise c.WinError(c.get_last_error())
                offset += written.value

            def read_response(length):
                result = bytearray()
                while len(result) < length:
                    part, received = c.create_string_buffer(length - len(result)), w.DWORD()
                    if not kernel.ReadFile(pipe, part, len(part), c.byref(received), None) or not received.value:
                        raise RuntimeError("剪貼簿轉換回應不完整")
                    result.extend(part.raw[:received.value])
                return bytes(result)

            magic, status, count, length = struct.unpack("<4sIII", read_response(16))
            if status != expected_status:
                raise RuntimeError(f"剪貼簿轉換預期狀態 {expected_status}，實際為 {status}")
            expected_body = b"" if expected_text is None else struct.pack("<I", len(expected_text)) + expected_text
            if magic != b"RI01" or count != expected_count or length != len(expected_body):
                raise RuntimeError("剪貼簿轉換回應格式不正確")
            if read_response(length) != expected_body:
                raise RuntimeError("字庫服務未按傳入文字套用自訂轉換規則")
        finally:
            kernel.CloseHandle(pipe)

    # 合成要求與宿主的剪貼簿測試資料不同。自訂詞組也與逐字結果不同。
    convert("外部简体\n🙂", "外部繁體\n🙂")
    clipboard_request(struct.pack("<4sBBHI", b"RI01", 0, 5, 0, 64 * 1024 * 1024 + 1), 0, expected_status=1)
    clipboard_request(struct.pack("<4sBBHI", b"RI01", 0, 5, 0, 0), 0, expected_status=4)
    clipboard_request(struct.pack("<4sBBH", b"RI01", 1, 5, 1), 0, expected_status=4)

    user32 = c.WinDLL("user32", use_last_error=True)
    user32.CreateWindowExW.argtypes = [w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD, c.c_int, c.c_int, c.c_int, c.c_int, t.PTR, t.PTR, t.PTR, t.PTR]
    user32.CreateWindowExW.restype = t.PTR
    user32.DestroyWindow.argtypes = [t.PTR]
    candidate_window = user32.CreateWindowExW(0x08080088, "STATIC", "", 0x80000000, 0, 0, 80, 30, None, None, None, None)
    if candidate_window:
        user32.DestroyWindow(candidate_window)
        print("沙盒可建立隱藏的候選視窗。", flush=True)
    else:
        print(f"沙盒建立候選視窗失敗：{c.get_last_error()}", flush=True)

    pipe = kernel.CreateFileW(pipe_name, 0x00120003, 0, None, 3, 0, None)
    if pipe == invalid:
        raise RuntimeError(f"沙盒無法連接測試字庫管道：{c.get_last_error()}")
    try:
        request = c.create_string_buffer(b"RI01\x01\x00\x01\x00z")
        written = w.DWORD()
        if not kernel.WriteFile(pipe, request, 9, c.byref(written), None) or written.value != 9:
            raise RuntimeError("測試查詢傳送失敗")
        def read_exact(length):
            result = bytearray()
            while len(result) < length:
                data, count = c.create_string_buffer(length - len(result)), w.DWORD()
                if not kernel.ReadFile(pipe, data, len(data), c.byref(count), None) or not count.value:
                    raise RuntimeError("測試查詢回應不完整")
                result.extend(data.raw[:count.value])
            return bytes(result)
        magic, status, count, length = struct.unpack("<4sIII", read_exact(16))
        body = read_exact(length)
        if magic != b"RI01" or status != 0 or count != 1 or "第二行".encode() in body:
            raise RuntimeError("查字回應應只包含縮略文字")
        snapshot, text_length = struct.unpack_from("<QI", body)
        text = body[12:].decode("utf-8")
        if not snapshot or text_length != len(body) - 12 or not text.endswith("…") or len(text) != 21:
            raise RuntimeError("長詞條縮略文字或快照不正確")
    finally:
        kernel.CloseHandle(pipe)
    # 長詞條超過一般反查請求的長度上限，透過本程序快照仍可取得完整字碼。
    pipe = kernel.CreateFileW(pipe_name, 0x00120003, 0, None, 3, 0, None)
    if pipe == invalid:
        raise c.WinError(c.get_last_error())
    try:
        request = c.create_string_buffer(struct.pack("<4sBBHQI", b"RI01", 0, 6, 12, snapshot, 0))
        written = w.DWORD()
        if not kernel.WriteFile(pipe, request, 20, c.byref(written), None) or written.value != 20:
            raise RuntimeError("反查請求傳送失敗")
        magic, status, count, length = struct.unpack("<4sIII", read_exact(16))
        body = read_exact(length)
        if magic != b"RI01" or status or count != 1 or body != struct.pack("<I", 1) + b"z":
            raise RuntimeError("以候選快照反查長詞條字碼失敗")
    finally:
        kernel.CloseHandle(pipe)
    print(f"SNAPSHOT_TEST {snapshot}", flush=True)
    if sys.stdin.readline().strip() != "snapshot checked":
        raise RuntimeError("測試未確認候選快照隔離")

    ole = c.WinDLL("ole32")
    ole.CoInitializeEx.argtypes = [t.PTR, t.DWORD]
    ole.CoInitializeEx.restype = t.HR
    ole.CoCreateInstance.argtypes = [c.POINTER(t.Guid), t.PTR, t.DWORD, c.POINTER(t.Guid), t.PPTR]
    ole.CoCreateInstance.restype = t.HR
    ole.CoRegisterClassObject.argtypes = [c.POINTER(t.Guid), t.PTR, t.DWORD, t.DWORD, c.POINTER(t.DWORD)]
    ole.CoRegisterClassObject.restype = t.HR
    check("CoInitializeEx", ole.CoInitializeEx(None, 2))
    dll = c.WinDLL(str(Path(dll_path)))
    dll.DllGetClassObject.argtypes = [c.POINTER(t.Guid), c.POINTER(t.Guid), t.PPTR]
    dll.DllGetClassObject.restype = t.HR
    factory = t.PTR()
    check("factory", dll.DllGetClassObject(c.byref(t.OUR_CLSID), c.byref(t.ICLASSFACTORY), c.byref(factory)))
    proxy = t.FactoryProxy(factory)
    registration = t.DWORD()
    check("register test factory", ole.CoRegisterClassObject(c.byref(t.OUR_CLSID), proxy.ptr, 1, 1, c.byref(registration)))
    manager = t.create_com(ole, "529a9e6b-6587-4f23-ab9e-9c7d683e3c50", "3e90ade3-7594-4cb0-bb58-69628f5f458c")
    profiles = t.create_com(ole, "33c53a50-f456-4884-b049-85fd643ecfed", "71c6e74c-0f28-11d8-a82a-00065b84435c")
    client = t.DWORD()
    check("ActivateEx UIElement only", t.call(manager, 14, [c.POINTER(t.DWORD), t.DWORD], c.byref(client), 4))
    hr, ui_source = t.query(manager, t.guid("4ea48a35-60ae-446f-8fd6-e6a8d82459f7"))
    check("query UI source", hr)
    hr, ui_manager = t.query(manager, t.guid("ea1ea135-19df-11d7-a6d2-00065b84435c"))
    check("query UI manager", hr)
    ui_sink = t.UiElementSink()
    ui_sink_id = t.guid("ea1ea136-19df-11d7-a6d2-00065b84435c")
    ui_cookie = t.DWORD()
    check("advise UI sink", t.call(ui_source, 3, [c.POINTER(t.Guid), t.PTR, c.POINTER(t.DWORD)], c.byref(ui_sink_id), ui_sink.ptr, c.byref(ui_cookie)))
    document = t.PTR()
    check("document", t.call(manager, 5, [t.PPTR], c.byref(document)))
    store = t.MemoryTextStore()
    context, cookie = t.PTR(), t.DWORD()
    check("context", t.call(document, 3, [t.DWORD, t.DWORD, t.PTR, t.PPTR, c.POINTER(t.DWORD)], client.value, 0, store.ptr, c.byref(context), c.byref(cookie)))
    check("push", t.call(document, 4, [t.PTR], context))
    check("focus", t.call(manager, 8, [t.PTR], document))
    check("activate profile", t.call(profiles, 3, [t.DWORD, c.c_uint16, c.POINTER(t.Guid), c.POINTER(t.Guid), t.PTR, t.DWORD], 1, 0x0404, c.byref(t.OUR_CLSID), c.byref(t.PROFILE), None, 0x10000004))
    if not proxy.processor:
        raise RuntimeError("AppContainer 內沒有啟用文字服務")
    hr, sink = t.query(proxy.processor, t.IKEYEVENTSINK)
    check("key sink", hr)

    def event(slot, value):
        eaten = t.LONG()
        check("key", t.call(sink, slot, [t.PTR, c.c_size_t, c.c_ssize_t, c.POINTER(t.LONG)], context, value, 0, c.byref(eaten)))
        return eaten.value

    def press(value):
        if event(4, value) != 1 or event(6, value) != 1:
            raise RuntimeError(f"文字服務沒有處理按鍵 {value:#x}")
        if event(5, value):
            event(7, value)

    def cycle_input_scheme(steps=1):
        press(0x73)
        for _ in range(steps):
            press(ord("7"))
        press(0x73)

    event(4, 0x10)
    if event(5, 0x10) != 1 or event(7, 0x10) != 0:
        raise RuntimeError("Shift 未能切換中文")
    previous_opened, previous_updates = len(ui_sink.opened), len(ui_sink.updated)
    press(ord("A"))
    if store.content() != "日":
        raise RuntimeError("倉頡組字文字不正確")
    opened = ui_sink.opened[previous_opened:]
    if len(opened) != 1 or opened[0] not in ui_sink.updated[previous_updates:]:
        raise RuntimeError("首次沙盒組字應只顯示候選")
    oleauto = c.WinDLL("oleaut32")
    oleauto.SysStringLen.argtypes = [t.PTR]
    oleauto.SysStringLen.restype = t.ULONG
    oleauto.SysFreeString.argtypes = [t.PTR]
    candidate_id = opened[0]
    element = t.PTR()
    check("host UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], candidate_id, c.byref(element)))
    hr, candidates = t.query(element, t.guid("85fad185-58ce-497a-9460-355366b64b9a"))
    check("sandbox candidate UI", hr)
    t.release(element)
    count = t.DWORD()
    check("candidate count", t.call(candidates, 9, [c.POINTER(t.DWORD)], c.byref(count)))
    if count.value < 2:
        raise RuntimeError("沙盒宿主收到的候選數量不正確")
    value = t.PTR()
    check("first candidate", t.call(candidates, 11, [t.DWORD, t.PPTR], 0, c.byref(value)))
    first = c.wstring_at(value, oleauto.SysStringLen(value))
    oleauto.SysFreeString(value)
    if first != "日":
        raise RuntimeError("沙盒宿主收到的首個候選不正確")
    t.release(candidates)
    press(0x20)
    if store.content() != "日" or candidate_id not in ui_sink.closed:
        raise RuntimeError("沙盒空格應立即上屏並關閉候選")
    press(ord("A"))
    press(ord("2"))
    if store.content() != "日曰":
        raise RuntimeError(f"第二候選未能上屏，測試文字：{store.content()!r}")

    cycle_input_scheme(3)
    for letter in "NGOXX":
        press(ord(letter))
    if not store.content().endswith("ngoxx"):
        raise RuntimeError("粵拼組字應顯示原始拼音")
    press(ord("1"))
    if not store.content().endswith("我"):
        raise RuntimeError("粵拼未能選出第五聲的「我」")
    before = store.content()
    for letter in "NGOXX":
        press(ord(letter))
    writes = store.write_count
    press(ord("2"))
    expected = "這是沙盒的自訂粵拼詞條超過二十個字元測試全文輸出\n第二行"
    assert store.content() == before + expected and store.wrote_payload_once(writes, expected)
    for number, expected in [("3", "昂"), ("4", "沙盒預測")]:
        before = store.content()
        for letter in "NGOXX":
            press(ord(letter))
        press(ord(number))
        assert store.content() == before + expected, "沙盒粵拼完整匹配與預測的順序不符"
    before = store.content()
    for letter in "MMQTEST":
        press(ord(letter))
    press(ord("9"))
    assert store.content() == before + "九", "沙盒粵拼應可用上排 9 選第九項"
    before = store.content()
    press(ord("Z"))
    press(ord("C"))
    press(ord("1"))
    assert store.content() == before + "合成简体\n第二行🙂", "沙盒粵拼以 zc 查剪貼簿原文"
    print("PASS: 沙盒粵拼完整及預測匹配排序、去重、自訂長詞完整上屏、數字 9 及 zc。", flush=True)
    cycle_input_scheme()
    for mode, keys, roots, nested_roots in [
        ("倉頡", (ord("A"),), "日 日月金日", "卜弓日山"),
        ("速成", (ord("A"),), "日 日日", "卜山"),
        ("筆劃", (0x68, 0x65, 0x67, 0x67), "丨乛一一", "丿乛丨乛一丿乛丶丶乛乛丶 丿乛丨乛一丿乛丶丶乛丶"),
    ]:
        before = store.content()
        for key in keys:
            press(key)
        for key, expected in [("Z", roots + "z"), ("X", roots + "zx")]:
            press(ord(key))
            actual = store.content()[len(before):]
            assert actual == expected, f"沙盒{mode} {key} 字根為 {actual!r}，預期 {expected!r}"
        press(0x28)  # 移至第二個完全同音候選「逸」。
        press(ord("Z"))
        actual = store.content()[len(before):]
        assert actual == nested_roots + "zxz", f"沙盒{mode}巢狀同音字根為 {actual!r}"
        press(0x08)  # 回到完全同音候選。
        press(ord("2"))
        assert store.content() == before + "逸", f"沙盒{mode}完全同音選字失敗"
        cycle_input_scheme()
    cycle_input_scheme()  # 粵拼 → 倉頡。
    print("PASS: 沙盒三種方案的 Z、X、巢狀同音字根與選字。", flush=True)
    before_reload = store.content()

    # 詞條更改前已顯示的候選仍須完整提交；下次組字才採用新版。
    press(ord("Z"))
    print("READY_FOR_RELOAD", flush=True)
    if sys.stdin.readline().strip() != "continue":
        raise RuntimeError("測試未收到重載訊號")
    writes = store.write_count
    press(ord("1"))
    old = "這是一條長文測試詞條超過二十個字元測試完整輸出" + "長" * 100 + "\n第二行"
    if store.content() != before_reload + old or not store.wrote_payload_once(writes, old):
        raise RuntimeError("重載前的多行長詞條未以一次編輯完整上屏")
    press(ord("Z"))
    press(ord("1"))
    if not store.content().endswith("即時更新詞條"):
        raise RuntimeError("沙盒內的既有程序未採用更新後字典")

    previous_opened, previous_updates = len(ui_sink.opened), len(ui_sink.updated)
    press(0x73)
    if len(ui_sink.opened) != previous_opened + 1 or ui_sink.opened[-1] not in ui_sink.updated[previous_updates:]:
        raise RuntimeError("沙盒宿主沒有收到首次 F4 選單顯示和內容更新")
    press(ord("6"))  # 設定下次登入預設中文。
    press(0x73)
    keyboard = (c.c_byte * 256)()
    if not user32.GetKeyboardState(c.byref(keyboard)):
        raise c.WinError(c.get_last_error())
    saved = bytes(keyboard)
    keyboard[0x11] = -128
    if not user32.SetKeyboardState(c.byref(keyboard)):
        raise c.WinError(c.get_last_error())
    try:
        press(0xBF)  # Ctrl+/ 將整個登入工作階段切為簡體。
    finally:
        user32.SetKeyboardState(c.byref((c.c_byte * 256).from_buffer_copy(saved)))
    press(ord("S"))
    press(ord("1"))
    if not store.content().endswith("发"):
        raise RuntimeError("沙盒內繁轉簡失敗")
    press(0x73)
    press(ord("5"))  # 關閉模糊音。
    for _ in range(3):
        press(ord("7"))  # 桌面宿主應繼承粵拼方案並採用精確拼法。
    press(0x73)
    print("READY_SHARED", flush=True)
    if sys.stdin.readline().strip() != "shared":
        raise RuntimeError("測試未收到桌面宿主切換中英模式的訊號。")
    hr, language_bar = t.query(manager, t.guid("ba468c55-9956-4fb1-a59d-52a7dd7cc6aa"))
    check("language bar manager", hr)
    item, label = t.PTR(), t.PTR()
    mode_id = t.guid("2c77a81e-41cc-4178-a3a7-5f8a987568e6")
    check("mode indicator item", t.call(language_bar, 4, [c.POINTER(t.Guid), t.PPTR], c.byref(mode_id), c.byref(item)))
    check("mode indicator after peer change", t.call(item, 11, [t.PPTR], c.byref(label)))
    badge = c.wstring_at(label, oleauto.SysStringLen(label))
    oleauto.SysFreeString(label)
    t.release(item)
    t.release(language_bar)
    if badge != "英" or event(4, ord("A")) != 0:
        raise RuntimeError("沙盒沒有繼承桌面宿主切換的英文模式。")
    print("PASS: 中英指示器在本程序再次按鍵前已採用其他程序的模式。", flush=True)
    event(4, 0x10)
    event(7, 0x10)
    press(0x73)
    press(ord("2"))  # 香港字 → 全字
    press(0x73)
    press(ord("S"))
    press(ord("X"))
    press(ord("1"))
    if not store.content().endswith("𠀀"):
        raise RuntimeError("沙盒內全字選項或補充平面字元失敗")

    press(ord("Z"))
    before_disconnect = store.content()
    print("READY_OFFLINE", flush=True)
    if sys.stdin.readline().strip() != "offline":
        raise RuntimeError("測試未收到離線訊號")
    press(ord("1"))
    if store.content() != before_disconnect:
        raise RuntimeError("字庫中斷時不應提交錯誤文字或清除組字")
    press(0x08)
    if store.content() != before_disconnect[:-1]:
        raise RuntimeError("字庫中斷後無法取消組字")
    print("READY_RESTART", flush=True)
    if sys.stdin.readline().strip() != "restarted":
        raise RuntimeError("測試未收到重啟訊號")
    # 驗證逾 64 KiB 的合成文字在重啟後仍能完整轉換。
    convert("简体" * 12000, "繁體" * 12000)
    press(ord("Z"))
    before_stale = store.content()
    print("READY_STALE", flush=True)
    if sys.stdin.readline().strip() != "stale":
        raise RuntimeError("測試未收到快照失效訊號")
    press(ord("1"))
    if store.content() != before_stale:
        raise RuntimeError("舊快照失效時不可直接提交重新查到的候選")
    press(ord("1"))
    if not store.content().endswith("即时更新词条"):
        raise RuntimeError("重啟後私人詞條應可直接選取，亦應保留簡體模式")
    print("PASS: 原候選快照失效後重新查詢，第二次選字才會上屏。", flush=True)

    def check_menu():
        press(0x73)
        element = t.PTR()
        check("F4 UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(element)))
        hr, candidates = t.query(element, t.guid("85fad185-58ce-497a-9460-355366b64b9a"))
        check("F4 menu list", hr)
        count = t.DWORD()
        check("F4 option count", t.call(candidates, 9, [c.POINTER(t.DWORD)], c.byref(count)))
        if count.value != 7:
            raise RuntimeError("沙盒 F4 應與一般宿主顯示同樣七項設定")
        for index, expected in [(4, "模糊音　關"), (5, "預設模式　中"), (6, "輸入方案　倉頡")]:
            value = t.PTR()
            check("F4 saved state", t.call(candidates, 11, [t.DWORD, t.PPTR], index, c.byref(value)))
            actual = c.wstring_at(value, oleauto.SysStringLen(value))
            oleauto.SysFreeString(value)
            if actual != expected:
                raise RuntimeError(f"字庫服務重啟後遺失 F4 設定，預期 {expected}，收到 {actual}")
        t.release(candidates)
        t.release(element)
        press(0x1B)

    check_menu()
    before_clipboard = store.content()
    press(ord("Z"))
    press(ord("V"))
    press(ord("1"))
    if store.content() != before_clipboard + "合成简体\n第二行🙂":
        raise RuntimeError("沙盒合成剪貼簿原文未完整上屏")
    check_menu()
    press(0x73)
    press(ord("1"))  # 簡 → 繁
    press(0x73)
    press(ord("Z"))
    press(ord("1"))
    if not store.content().endswith("即時更新詞條"):
        raise RuntimeError("字庫恢復後無法重新查字")

    before_clipboard = store.content()
    press(ord("Z"))
    press(ord("V"))
    writes = store.write_count
    press(ord("2"))
    converted = "合成繁體\n第二行🙂"
    if store.content() != before_clipboard + converted or not store.wrote_payload_once(writes, converted):
        raise RuntimeError("沙盒合成剪貼簿簡轉繁候選未以一次提交完整上屏")
    print("PASS: 沙盒剪貼簿原文、自訂簡轉繁、長文封包及輸入限制。", flush=True)

    before = store.content()
    cycle_input_scheme()  # 倉頡 → 速成
    press(ord("O"))
    press(ord("F"))
    press(ord("1"))
    assert store.content() == before + "你", "沙盒速成應經字庫服務查詢並上屏"

    def check_shared_shortcut():
        before = store.content()
        for letter in "MYNOTE":
            press(ord(letter))
        writes = store.write_count
        press(ord("1"))
        expected = "跨方案測試詞\n第二行"
        assert store.content() == before + expected and store.wrote_payload_once(writes, expected)

    check_shared_shortcut()
    before = store.content()
    press(0x73)
    press(ord("7"))  # 速成 → 筆劃
    press(ord("2"))  # 全字 → 香港字
    press(0x73)
    started = time.perf_counter()
    press(0x67)  # 小鍵盤 7，橫
    published = time.perf_counter()
    element, value = t.PTR(), t.PTR()
    check("Horizontal stroke UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(element)))
    hr, candidates = t.query(element, t.guid("ea1ea138-19df-11d7-a6d2-00065b84435c"))
    check("Horizontal stroke candidates", hr)
    count = t.DWORD()
    check("Horizontal stroke count", t.call(candidates, 9, [c.POINTER(t.DWORD)], c.byref(count)))
    assert count.value > 8000
    enumerate_started = time.perf_counter()
    for index in range(count.value):
        check("Read host-drawn preview", t.call(candidates, 11, [t.DWORD, t.PPTR], index, c.byref(value)))
        assert oleauto.SysStringLen(value) > 0
        oleauto.SysFreeString(value)
    enumerated = time.perf_counter()
    press(0x27)
    flags = t.DWORD()
    check("Host selection change flags", t.call(candidates, 7, [c.POINTER(t.DWORD)], c.byref(flags)))
    print(f"UI-less stroke: {count.value} previews, publish {(published-started)*1000:.2f} ms, enumerate {(enumerated-enumerate_started)*1000:.2f} ms, selection flags 0x{flags.value:02x}", flush=True)
    assert flags.value == 4, "只移動選字時只應標記選取更新"
    print("READY_STROKE_EXPIRE", flush=True)
    assert sys.stdin.readline().strip() == "stroke expired"
    before_expiry = store.content()
    opened_before = len(ui_sink.opened)
    t.call(candidates, 15, [t.DWORD], 12)
    assert t.call(candidates, 16, []) < 0, "失效的快照不可確認選字"
    assert store.content() == before_expiry, "失效的快照改動了原文"
    assert t.call(candidates, 16, []) < 0, "同一舊候選介面不可確認新清單"
    new_counts = []
    for new_id in ui_sink.opened[opened_before:]:
        new_element = t.PTR()
        check("Updated UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], new_id, c.byref(new_element)))
        hr, new_candidates = t.query(new_element, t.guid("ea1ea138-19df-11d7-a6d2-00065b84435c"))
        if hr >= 0:
            check("Refreshed stroke count", t.call(new_candidates, 9, [c.POINTER(t.DWORD)], c.byref(count)))
            new_counts.append(count.value)
            t.release(new_candidates)
        t.release(new_element)
    assert new_counts == [2], new_counts
    print("PASS: Broker 重啟更換候選後，舊介面不能選取，新介面回報兩筆。", flush=True)
    t.release(candidates)
    t.release(element)
    press(0x1B)
    print("READY_STROKE_RESTORE", flush=True)
    assert sys.stdin.readline().strip() == "stroke restored"
    press(0x73)
    press(ord("2"))  # 香港字 → 全字
    press(0x73)
    press(ord("L"))
    element = t.PTR()
    check("Stroke UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(element)))
    hr, candidates = t.query(element, t.guid("ea1ea138-19df-11d7-a6d2-00065b84435c"))
    check("Stroke candidates", hr)
    count = t.DWORD()
    check("Full wildcard count", t.call(candidates, 9, [c.POINTER(t.DWORD)], c.byref(count)))
    assert count.value > 100_000, f"通配首筆應涵蓋整份碼表，實際收到 {count.value} 個候選"
    value = t.PTR()
    check("Read a candidate on page two", t.call(candidates, 11, [t.DWORD, t.PPTR], 9, c.byref(value)))
    page_two = c.wstring_at(value, oleauto.SysStringLen(value))
    assert page_two, "應可讀取第二頁候選"
    oleauto.SysFreeString(value)
    t.release(candidates)
    t.release(element)
    for _ in range(9):
        press(0x27)
    press(ord("1"))
    assert store.content() == before + page_two, "第二頁首項預覽和上屏結果應一致"
    before = store.content()
    press(0x68)
    press(ord("K"))
    press(0x67)
    press(0x67)
    press(ord("1"))
    assert store.content() == before + "日", "沙盒筆劃應經字庫服務查詢並上屏"
    check_shared_shortcut()
    print("PASS: 沙盒速成、筆劃通配、小鍵盤及共用長碼完整上屏。", flush=True)

    t.release(sink)
    check("unfocus", t.call(manager, 8, [t.PTR], None))
    check("pop", t.call(document, 5, [t.DWORD], 1))
    t.release(context)
    t.release(document)
    check("unadvise UI sink", t.call(ui_source, 4, [t.DWORD], ui_cookie.value))
    t.release(ui_source)
    t.release(ui_manager)
    check("deactivate", t.call(manager, 4, []))
    t.release(proxy.processor)
    t.release(manager)
    t.release(profiles)
    check("revoke", ole.CoRevokeClassObject(registration.value))
    t.release(factory)
    if len(sys.argv) > 6:
        registered = t.PTR()
        check("系統登錄的文字服務", ole.CoCreateInstance(c.byref(t.OUR_CLSID), None, 1, c.byref(t.ITEXTINPUTPROCESSOR), c.byref(registered)))
        if not kernel.GetModuleHandleW(Path(sys.argv[6]).name):
            raise RuntimeError("沙盒未載入目前登錄的輸入法 DLL")
        t.release(registered)
        ole.CoGetClassObject.argtypes = [c.POINTER(t.Guid), t.DWORD, t.PTR, c.POINTER(t.Guid), t.PPTR]
        ole.CoGetClassObject.restype = t.HR
        system_factory = t.PTR()
        check("取得已登錄類別工廠", ole.CoGetClassObject(c.byref(t.OUR_CLSID), 1, None, c.byref(t.ICLASSFACTORY), c.byref(system_factory)))
        system_proxy, registration = t.FactoryProxy(system_factory), t.DWORD()
        check("建立正式版測試代理", ole.CoRegisterClassObject(c.byref(t.OUR_CLSID), system_proxy.ptr, 1, 1, c.byref(registration)))
        manager = t.create_com(ole, "529a9e6b-6587-4f23-ab9e-9c7d683e3c50", "3e90ade3-7594-4cb0-bb58-69628f5f458c")
        profiles = t.create_com(ole, "33c53a50-f456-4884-b049-85fd643ecfed", "71c6e74c-0f28-11d8-a82a-00065b84435c")
        client = t.DWORD()
        check("正式版 TSF 啟用", t.call(manager, 14, [c.POINTER(t.DWORD), t.DWORD], c.byref(client), 4))
        document, context, cookie = t.PTR(), t.PTR(), t.DWORD()
        store = t.MemoryTextStore()
        check("正式版文件", t.call(manager, 5, [t.PPTR], c.byref(document)))
        check("正式版文字區", t.call(document, 3, [t.DWORD, t.DWORD, t.PTR, t.PPTR, c.POINTER(t.DWORD)], client.value, 0, store.ptr, c.byref(context), c.byref(cookie)))
        check("正式版推入文字區", t.call(document, 4, [t.PTR], context))
        check("正式版焦點", t.call(manager, 8, [t.PTR], document))
        check("正式版設定檔啟用", t.call(profiles, 3, [t.DWORD, c.c_uint16, c.POINTER(t.Guid), c.POINTER(t.Guid), t.PTR, t.DWORD], 1, 0x0404, c.byref(t.OUR_CLSID), c.byref(t.PROFILE), None, 0x10000004))
        if not system_proxy.processor:
            raise RuntimeError("TSF 未建立已登錄的正式版文字服務")
        hr, sink = t.query(system_proxy.processor, t.IKEYEVENTSINK)
        check("正式版按鍵介面", hr)
        hr, bar = t.query(manager, t.guid("ba468c55-9956-4fb1-a59d-52a7dd7cc6aa"))
        check("正式版語言列介面", hr)
        mode, value = t.PTR(), t.PTR()
        mode_guid = t.guid("2c77a81e-41cc-4178-a3a7-5f8a987568e6")
        check("正式版中英項目", t.call(bar, 4, [c.POINTER(t.Guid), t.PPTR], c.byref(mode_guid), c.byref(mode)))
        check("正式版目前模式", t.call(mode, 11, [t.PPTR], c.byref(value)))
        old_ascii = c.wstring_at(value, oleauto.SysStringLen(value)) == "英"
        oleauto.SysFreeString(value)
        t.release(mode)
        t.release(bar)

        def toggle_system_mode():
            event(4, 0x10)
            if event(5, 0x10) != 1 or event(7, 0x10) != 0:
                raise RuntimeError("正式版無法切換中英模式")

        if old_ascii:
            toggle_system_mode()
        try:
            press(ord("A"))
            press(ord("2"))
            if store.content() != "曰":
                raise RuntimeError("已註冊的輸入法未能在沙盒內查字及上屏")
        finally:
            if old_ascii:
                toggle_system_mode()
        t.release(sink)
        check("正式版清除焦點", t.call(manager, 8, [t.PTR], None))
        check("正式版移除文字區", t.call(document, 5, [t.DWORD], 1))
        t.release(context)
        t.release(document)
        check("正式版 TSF 停用", t.call(manager, 4, []))
        t.release(system_proxy.processor)
        t.release(manager)
        t.release(profiles)
        check("撤銷正式版測試代理", ole.CoRevokeClassObject(registration.value))
        t.release(system_factory)
        print("PASS: 沙盒可透過 Windows COM 登錄載入正式 DLL、使用實際字庫服務輸入；私人字典仍不能直接讀取。", flush=True)
    ole.CoUninitialize()
    print("PASS: AppContainer TSF、私人詞條與多行、檔案隔離、共用狀態、字典重載及斷線恢復。", flush=True)


if __name__ == "__main__":
    main()
