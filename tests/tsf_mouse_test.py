"""隔離桌面、真實 TSF：滑鼠取消組字及點選完整候選，不操作使用者桌面。"""
import ctypes as c
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import uuid

sys.dont_write_bytecode = True
import tsf_real_store_test as t

u = c.WinDLL("user32", use_last_error=True)
k = c.WinDLL("kernel32", use_last_error=True)
k.FreeLibrary.argtypes = [t.PTR]
ole = t.load_ole32()
u.CreateDesktopW.argtypes = [c.c_wchar_p, t.PTR, t.PTR, t.DWORD, t.DWORD, t.PTR]
u.CreateDesktopW.restype = t.PTR
u.SetThreadDesktop.argtypes = [t.PTR]
u.CloseDesktop.argtypes = [t.PTR]
u.CreateWindowExW.argtypes = [t.DWORD, c.c_wchar_p, c.c_wchar_p, t.DWORD, t.LONG, t.LONG,
                             t.LONG, t.LONG, t.PTR, t.PTR, t.PTR, t.PTR]
u.CreateWindowExW.restype = t.PTR
u.SetFocus.argtypes = [t.PTR]
u.SetFocus.restype = t.PTR
u.GetFocus.restype = t.PTR
u.DestroyWindow.argtypes = [t.PTR]
u.PostMessageW.argtypes = [t.PTR, t.DWORD, c.c_size_t, c.c_ssize_t]
u.GetWindowTextW.argtypes = [t.PTR, c.c_wchar_p, c.c_int]
u.IsWindowVisible.argtypes = [t.PTR]
u.GetKeyboardState.argtypes = [c.POINTER(c.c_ubyte)]
u.SetKeyboardState.argtypes = [c.POINTER(c.c_ubyte)]
callback_type = c.WINFUNCTYPE(c.c_int, t.PTR, c.c_ssize_t)
u.EnumThreadWindows.argtypes = [t.DWORD, callback_type, c.c_ssize_t]


class Point(c.Structure):
    _fields_ = [("x", t.LONG), ("y", t.LONG)]


class Rect(c.Structure):
    _fields_ = [("left", t.LONG), ("top", t.LONG), ("right", t.LONG), ("bottom", t.LONG)]


u.GetWindowRect.argtypes = [t.PTR, c.POINTER(Rect)]
u.WindowFromPoint.argtypes = [Point]
u.WindowFromPoint.restype = t.PTR


class Message(c.Structure):
    _fields_ = [("window", t.PTR), ("message", t.DWORD), ("wparam", c.c_size_t),
                ("lparam", c.c_ssize_t), ("time", t.DWORD), ("point", Point), ("private", t.DWORD)]


u.PeekMessageW.argtypes = [c.POINTER(Message), t.PTR, t.DWORD, t.DWORD, t.DWORD]
u.DispatchMessageW.argtypes = [c.POINTER(Message)]


class WindowClass(c.Structure):
    _fields_ = [
        ("style", t.DWORD), ("proc", t.PTR), ("class_extra", c.c_int), ("window_extra", c.c_int),
        ("instance", t.PTR), ("icon", t.PTR), ("cursor", t.PTR), ("brush", t.PTR),
        ("menu", c.c_wchar_p), ("name", c.c_wchar_p),
    ]


u.RegisterClassW.argtypes = [c.POINTER(WindowClass)]
u.RegisterClassW.restype = c.c_uint16
k.GetModuleHandleW.argtypes = [c.c_wchar_p]
k.GetModuleHandleW.restype = t.PTR


class FakeKeyManager:
    """隔離桌面不載入目前使用者 TIP；編輯內容仍使用真正的 TSF context。"""

    def __init__(self, manager=None):
        self.refs = 1
        self.manager = manager
        self.callbacks = [
            t.WIN(t.HR, t.PTR, c.POINTER(t.Guid), t.PPTR)(self.query),
            t.WIN(t.ULONG, t.PTR)(self.add_ref),
            t.WIN(t.ULONG, t.PTR)(self.release),
            t.WIN(t.HR, t.PTR, t.DWORD, t.PTR, t.LONG)(self.advise),
            t.WIN(t.HR, t.PTR, t.DWORD)(self.unadvise),
        ]
        self.table = (t.PTR * len(self.callbacks))(*[c.cast(fn, t.PTR).value for fn in self.callbacks])
        self.object = t.Obj(c.cast(self.table, c.POINTER(t.PTR)))
        self.ptr = c.cast(c.pointer(self.object), t.PTR)

    def query(self, this, iid, out):
        if self.manager and bytes(iid.contents) in (
            bytes(t.guid("ea1ea135-19df-11d7-a6d2-00065b84435c")),  # ITfUIElementMgr
            bytes(t.guid("aa80e801-2021-11d2-93e0-0060b067b86e")),  # ITfThreadMgr
            bytes(t.guid("4ea48a35-60ae-446f-8fd6-e6a8d82459f7")),  # ITfSource
        ):
            hr, result = t.query(self.manager, iid.contents)
            out[0] = result.value if result else None
            return hr
        if bytes(iid.contents) not in (bytes(t.IUNKNOWN), bytes(t.guid("aa80e7f0-2021-11d2-93e0-0060b067b86e"))):
            out[0] = None
            return t.E_NOINTERFACE
        out[0] = this
        self.refs += 1
        return 0

    def add_ref(self, this):
        self.refs += 1
        return self.refs

    def release(self, this):
        self.refs -= 1
        return self.refs

    def advise(self, this, client, sink, foreground):
        return 0

    def unadvise(self, this, client):
        return 0


def worker(dll_path, ui_less=False, regression=None):
    desktop = u.CreateDesktopW(f"rust-ime-mouse-{uuid.uuid4()}", None, None, 0, 0xF01FF, None)
    if not desktop or not u.SetThreadDesktop(desktop):
        raise OSError(c.get_last_error(), "無法建立隔離桌面")
    t.checked("CoInitializeEx", ole.CoInitializeEx(None, 2))
    dll = c.WinDLL(str(dll_path))
    dll.DllGetClassObject.argtypes = [c.POINTER(t.Guid), c.POINTER(t.Guid), t.PPTR]
    dll.DllGetClassObject.restype = t.HR
    factory = t.PTR()
    t.checked("Class factory", dll.DllGetClassObject(c.byref(t.OUR_CLSID), c.byref(t.ICLASSFACTORY), c.byref(factory)))
    manager = t.create_com(ole, "529a9e6b-6587-4f23-ab9e-9c7d683e3c50", "aa80e801-2021-11d2-93e0-0060b067b86e")
    client = t.DWORD()
    t.checked("Activate thread", t.call(manager, 3, [c.POINTER(t.DWORD)], c.byref(client)))
    document = t.PTR()
    t.checked("Document", t.call(manager, 5, [t.PPTR], c.byref(document)))
    store = t.MemoryTextStore()
    if regression and regression != "anchor":
        store.layout_origin = (108, 108)
    context, cookie = t.PTR(), t.DWORD()
    t.checked("Context", t.call(document, 3, [t.DWORD, t.DWORD, t.PTR, t.PPTR, c.POINTER(t.DWORD)],
                                client.value, 0, store.ptr, c.byref(context), c.byref(cookie)))
    t.checked("Push", t.call(document, 4, [t.PTR], context))
    # 測試宿主也必須能接收真正的滑鼠命中；STATIC 預設會穿透滑鼠。
    name, instance = "STATIC", None
    if regression == "worksheet-anchor":
        name, instance = "EXCEL7", k.GetModuleHandleW(None)
        window_class = WindowClass(proc=c.cast(u.DefWindowProcW, t.PTR), instance=instance, name=name)
        if not u.RegisterClassW(c.byref(window_class)):
            raise c.WinError(c.get_last_error())
    hwnd = u.CreateWindowExW(0x08000000, name, "隔離測試", 0x90000100,
                             100, 100, 480, 230, None, None, instance, None)
    if not hwnd:
        raise OSError(c.get_last_error(), "無法建立隔離測試視窗")
    store.window = hwnd
    previous = t.PTR()
    t.checked("Associate focus", t.call(manager, 9, [t.PTR, t.PTR, t.PPTR], hwnd, document, c.byref(previous)))
    t.release(previous)
    u.SetFocus(hwnd)
    if u.GetFocus() != hwnd:
        raise RuntimeError("隔離視窗未取得執行緒焦點")
    t.checked("Set document focus", t.call(manager, 8, [t.PTR], document))
    processor = t.PTR()
    t.checked("Create text service", t.call(factory, 3, [t.PTR, c.POINTER(t.Guid), t.PPTR],
                                              None, c.byref(t.ITEXTINPUTPROCESSOR), c.byref(processor)))
    fake_keys = FakeKeyManager(manager)
    source = None
    ui_sink = None
    sink_cookie = t.DWORD()
    if ui_less:
        hr, source = t.query(manager, t.guid("4ea48a35-60ae-446f-8fd6-e6a8d82459f7"))
        t.checked("Query source", hr)
        ui_sink = t.UiElementSink()
        ui_sink_id = t.guid("ea1ea136-19df-11d7-a6d2-00065b84435c")
        t.checked("Advise UI sink", t.call(source, 3, [c.POINTER(t.Guid), t.PTR, c.POINTER(t.DWORD)],
                                            c.byref(ui_sink_id), ui_sink.ptr, c.byref(sink_cookie)))
        hr, processor_ex = t.query(processor, t.guid("6e4e2102-f9cd-433d-b496-303ce03a6507"))
        t.checked("Query processor Ex", hr)
        t.checked("Activate UI-less", t.call(processor_ex, 5, [t.PTR, t.DWORD, t.DWORD], fake_keys.ptr, client.value, 4))
        t.release(processor_ex)
    else:
        t.checked("Activate text service", t.call(processor, 3, [t.PTR, t.DWORD], fake_keys.ptr, client.value))
    hr, sink = t.query(processor, t.IKEYEVENTSINK)
    t.checked("Key sink", hr)

    def event(slot, key):
        eaten = t.LONG()
        t.checked("key", t.call(sink, slot, [t.PTR, c.c_size_t, c.c_ssize_t, c.POINTER(t.LONG)],
                                  context, key, 0, c.byref(eaten)))
        return eaten.value

    def press(key):
        if event(4, key) != 1 or event(6, key) != 1:
            raise RuntimeError(f"按鍵未處理：{key:#x}")
        if event(5, key):
            event(7, key)

    def cycle_scheme(steps=1):
        press(0x73)
        for _ in range(steps):
            press(ord("7"))
        press(0x73)

    def ctrl_slash():
        keyboard_type = c.c_ubyte * 256
        saved = keyboard_type()
        if not u.GetKeyboardState(saved):
            raise c.WinError(c.get_last_error())
        modified = keyboard_type(*saved)
        modified[0x11] |= 0x80
        if not u.SetKeyboardState(modified):
            raise c.WinError(c.get_last_error())
        try:
            press(0xbf)
        finally:
            if not u.SetKeyboardState(saved):
                raise c.WinError(c.get_last_error())

    def click(window, x, y):
        rect = Rect()
        if not u.GetWindowRect(window, c.byref(rect)):
            raise OSError(c.get_last_error(), "無法取得隔離視窗座標")
        target = u.WindowFromPoint(Point(rect.left + x, rect.top + y))
        if target != window:
            raise RuntimeError("Windows 滑鼠命中測試未指向要點擊的視窗")
        if not u.PostMessageW(window, 0x201, 0, (y << 16) | x):
            raise OSError(c.get_last_error(), "無法傳送隔離滑鼠測試")
        message = Message()
        if not u.PeekMessageW(c.byref(message), window, 0x201, 0x201, 1):
            raise RuntimeError("無法取得隔離滑鼠訊息")
        u.DispatchMessageW(c.byref(message))

    def candidate_window(allow_hidden=False):
        found = []

        @callback_type
        def visit(window, unused):
            name = c.create_unicode_buffer(512)
            u.GetWindowTextW(window, name, len(name))
            if u.IsWindowVisible(window) and name.value.startswith("1. "):
                found.append(window)
            return 1

        u.EnumThreadWindows(k.GetCurrentThreadId(), visit, 0)
        if allow_hidden and not found:
            return None
        if not regression and not found:
            # 無 TSF 版面嘅測試宿主須泵訊息，等首次定位逾時後顯示。
            deadline = time.monotonic() + .5
            while not found and time.monotonic() < deadline:
                pump_messages()
                u.EnumThreadWindows(k.GetCurrentThreadId(), visit, 0)
                if not found:
                    time.sleep(.003)
        if len(found) != 1:
            raise RuntimeError(f"候選窗數量不正確：{len(found)}")
        return found[0]

    def pump_messages():
        message = Message()
        while u.PeekMessageW(c.byref(message), None, 0, 0, 1):
            u.DispatchMessageW(c.byref(message))

    def host_edit(start, end, text):
        units = text.encode("utf-16-le")
        count = len(units) // 2
        data = (c.c_uint16 * count).from_buffer_copy(units)
        change = t.Change()
        store.replace(start, end, data, count, c.pointer(change))
        t.checked("Host edits document", t.call(
            store.sink, 3, [t.DWORD, c.POINTER(t.Change)], 0, c.byref(change)))
        t.checked("Host changes selection", t.call(store.sink, 4, []))

    def host_selection(start, end):
        store.start, store.end = start, end
        t.checked("Host changes selection", t.call(store.sink, 4, []))

    def candidate_behavior(ui_manager, element_id):
        element = t.PTR()
        t.checked("Candidate UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR],
                                                element_id, c.byref(element)))
        hr, behavior = t.query(element, t.guid("85fad185-58ce-497a-9460-355366b64b9a"))
        t.release(element)
        t.checked("Candidate behavior", hr)
        return behavior

    def visible_toast(label):
        found = []
        @callback_type
        def visit(window, unused):
            name = c.create_unicode_buffer(512)
            u.GetWindowTextW(window, name, len(name))
            if u.IsWindowVisible(window) and name.value == label:
                found.append(window)
            return 1
        u.EnumThreadWindows(k.GetCurrentThreadId(), visit, 0)
        if len(found) != 1:
            raise RuntimeError(f"狀態提示 {label} 數量不正確：{len(found)}")
        return found[0]

    event(4, 0x10)
    event(5, 0x10)
    event(7, 0x10)
    if regression == "focus":
        # A、B 使用同一 HWND，焦點切換期間原 context 一直留在堆疊。
        other = t.PTR()
        t.checked("Second document", t.call(manager, 5, [t.PPTR], c.byref(other)))
        other_store = t.MemoryTextStore()
        other_store.window = hwnd

        def push(doc):
            top, edit_cookie = t.PTR(), t.DWORD()
            t.checked("Second context", t.call(
                doc, 3, [t.DWORD, t.DWORD, t.PTR, t.PPTR, c.POINTER(t.DWORD)],
                client.value, 0, other_store.ptr, c.byref(top), c.byref(edit_cookie)))
            t.checked("Push alternate context", t.call(doc, 4, [t.PTR], top))
            return top

        def expect_no_stale_edit():
            assert u.GetFocus() == hwnd
            store.grant_deferred_write()
            pump_messages()
            assert store.write_count == 0, "延後寫入失焦的舊文件"
            assert other_store.write_count == 0

        other_context = push(other)
        store.defer_write_once = True
        press(ord("A"))
        t.checked("Focus other document", t.call(manager, 8, [t.PTR], other))
        expect_no_stale_edit()
        t.checked("Restore original document", t.call(manager, 8, [t.PTR], document))
        store.defer_write_once = True
        press(ord("A"))
        store.before_get_selection = lambda: t.checked(
            "Document focus changes inside the pending edit session", t.call(manager, 8, [t.PTR], other))
        expect_no_stale_edit()
        assert store.before_get_selection is None
        t.checked("Restore original document after callback", t.call(manager, 8, [t.PTR], document))

        store.defer_write_once = True
        press(ord("A"))
        # 非前景的隔離桌面不會為 SetFocus 送出文件通知。此段另外驗證宿主
        # 會通知時，返回同一文件也不能使舊的編輯工作階段重新有效。
        hr, focus_sink = t.query(processor, t.guid("aa80e80e-2021-11d2-93e0-0060b067b86e"))
        t.checked("Query document focus sink", hr)
        t.checked("Focus other document", t.call(manager, 8, [t.PTR], other))
        t.checked("Notify document focus change", t.call(focus_sink, 5, [t.PTR, t.PTR], other, document))
        t.checked("Restore original document", t.call(manager, 8, [t.PTR], document))
        t.checked("Notify returning to the document", t.call(focus_sink, 5, [t.PTR, t.PTR], document, other))
        t.release(focus_sink)
        expect_no_stale_edit()
        t.checked("Pop second document", t.call(other, 5, [t.DWORD], 1))
        t.release(other_context)
        t.release(other)

        for pop_before_lock in (False, True):
            store.defer_write_once = True
            press(ord("A"))
            other_context = push(document)
            if pop_before_lock:
                t.checked("Pop alternate context", t.call(document, 5, [t.DWORD], 0))
            expect_no_stale_edit()
            if not pop_before_lock:
                t.checked("Pop alternate context", t.call(document, 5, [t.DWORD], 0))
            t.release(other_context)
        press(ord("A"))
        press(ord("1"))
        assert store.content() == "日"
    elif regression == "queue":
        def host_key(key, release=True):
            tested = event(4, key)
            eaten = event(6, key) if tested else 0
            if eaten and release:
                event(7, key)
            elif not eaten and key == 0x0D:
                host_edit(store.start, store.end, "\n")
            elif not eaten and key == 0x08 and store.start:
                host_edit(store.start - 1, store.end, "")
            elif not eaten and key == 0x2E and store.end < len(store.text):
                host_edit(store.start, store.end + 1, "")
            return eaten

        observed = []
        for defer in (False, True):
            for key in (0x0D, 0x08, 0x2E):
                host_edit(0, len(store.text), "前後" if key == 0x2E else "前")
                host_selection(1, 1)
                store.defer_write_once = defer
                press(ord("A"))
                press(ord("2"))
                eaten = host_key(key)
                if store.deferred_lock:
                    store.grant_deferred_write()
                pump_messages()
                observed.append((defer, key, eaten, store.content(), store.start, store.end))
        assert observed == [
            (False, 0x0D, 0, "前曰\n", 3, 3), (False, 0x08, 0, "前", 1, 1),
            (False, 0x2E, 0, "前曰", 2, 2),
            (True, 0x0D, 0, "前曰\n", 3, 3), (True, 0x08, 0, "前", 1, 1),
            (True, 0x2E, 0, "前曰", 2, 2),
        ], observed

        # 寫鎖仍未釋放時，避免宿主退格刪掉排隊選字之前的原有文字。
        host_edit(0, len(store.text), "前")
        press(ord("A"))
        store.defer_write_once = store.refuse_sync_until_grant = True
        press(ord("2"))
        assert host_key(0x08, release=False) == 1 and store.content() == "前日"
        assert event(5, 0x08) == 1
        visible_toast("等待上屏，請再按一次")
        store.grant_deferred_write()
        pump_messages()
        assert (store.content(), store.start, store.end) == ("前曰", 2, 2)
        assert host_key(0x08) == 0
        assert (event(5, 0x08), event(7, 0x08)) == (0, 0), "長按恢復後仍攔截宿主 KeyUp"
        assert (store.content(), store.start, store.end) == ("前", 1, 1)

        store.defer_write_once = True
        press(ord("A"))
        assert (event(4, 0x10), event(5, 0x10), event(7, 0x10)) == (0, 1, 0)
        assert event(4, ord("A")) == 0, "佇列中的單獨 Shift 應讓英文字母交給宿主"
        store.grant_deferred_write()
        pump_messages()
        assert store.content() == "前a", "Shift 應提交原碼並切換英文"
    elif regression == "window-cancel":
        host_edit(0, 0, "頭原文尾")
        host_selection(1, 3)
        press(ord("A"))
        assert store.content() == "頭日尾"
        window = candidate_window()
        t.checked("Leave active window", t.call(manager, 8, [t.PTR], None))
        t.checked("Notify window focus loss", t.call(sink, 3, [t.LONG], 0))
        pump_messages()
        assert store.content() == "頭尾" and not u.IsWindowVisible(window), store.content()
        t.checked("Return to original window", t.call(manager, 8, [t.PTR], document))
        t.checked("Notify window focus return", t.call(sink, 3, [t.LONG], 1))
        host_selection(1, 1)
        press(ord("A"))
        press(ord("1"))
        assert store.content() == "頭日尾", store.content()
    elif regression in ("click-cancel-lock", "focus-cancel-lock", "edit-before-cancel"):
        original = "原本末" if regression == "click-cancel-lock" else "原末"
        host_edit(0, 0, original)
        host_selection(0, len(original) - 1)
        press(ord("A"))
        window = candidate_window()
        assert store.content() == "日末"
        store.defer_write_once = store.refuse_sync_until_grant = True
        if regression == "focus-cancel-lock":
            other = t.PTR()
            t.checked("Second document", t.call(manager, 5, [t.PPTR], c.byref(other)))
            other_store = t.MemoryTextStore()
            other_store.window = hwnd
            other_context, other_cookie = t.PTR(), t.DWORD()
            t.checked("Second context", t.call(other, 3, [t.DWORD, t.DWORD, t.PTR, t.PPTR,
                        c.POINTER(t.DWORD)], client.value, 0, other_store.ptr,
                        c.byref(other_context), c.byref(other_cookie)))
            t.checked("Push second context", t.call(other, 4, [t.PTR], other_context))
            t.checked("Focus second document", t.call(manager, 8, [t.PTR], other))
            if store.defer_write_once:
                # 隔離桌面也覆蓋宿主送出焦點通知、舊 context 留在堆疊的路徑。
                hr, focus_sink = t.query(processor, t.guid("aa80e80e-2021-11d2-93e0-0060b067b86e"))
                t.checked("Query focus sink", hr)
                t.checked("Notify new document focus", t.call(focus_sink, 5, [t.PTR, t.PTR], other, document))
                t.release(focus_sink)
            context, old_context = other_context, context
            press(ord("A"))
            assert other_store.content() == "日"
            assert store.deferred_lock
            store.grant_deferred_write()
            assert (store.content(), other_store.content()) == ("末", "日"), (
                store.content(), other_store.content())
            press(ord("2"))
            pump_messages()
            assert (store.content(), other_store.content()) == ("末", "曰")
            context = old_context
            t.checked("Focus original document", t.call(manager, 8, [t.PTR], document))
            t.checked("Pop second document", t.call(other, 5, [t.DWORD], 1))
            t.release(other_context)
            t.release(other)
        else:
            click(hwnd, 10, 10)
            assert store.deferred_lock
            host_selection(2, 2)
            checked_hidden = not u.IsWindowVisible(window)
            if regression == "edit-before-cancel":
                host_edit(0, 1, "新")
                host_selection(2, 2)
            store.grant_deferred_write()
            pump_messages()
            expected = "新末" if regression == "edit-before-cancel" else "末"
            assert checked_hidden and (store.content(), store.start, store.end) == (
                expected, len(expected), len(expected)), (
                checked_hidden, store.content(), store.start, store.end)
            assert event(4, ord("2")) == 0, "點擊別處後仍由舊候選攔截數字"
    elif regression in ("cancel-lock-refused", "cancel-during-write", "commit-during-cancel"):
        host_edit(0, 0, "原末")
        host_selection(0, 1)
        committed = regression == "commit-during-cancel"
        if regression != "cancel-lock-refused":
            def lose_focus():
                t.checked("Focus leaves the document during SetText", t.call(manager, 8, [t.PTR], None))
                t.checked("Notify focus loss during SetText", t.call(sink, 3, [t.LONG], 0))

            if committed:
                press(ord("A"))
            store.after_set_text = lose_focus
            press(ord("1") if committed else ord("A"))
            assert store.after_set_text is None
            t.checked("Restore document focus", t.call(manager, 8, [t.PTR], document))
            t.checked("Notify focus return", t.call(sink, 3, [t.LONG], 1))
        else:
            press(ord("A"))
            store.fail_lock_once = True
            click(hwnd, 10, 10)
            assert not store.fail_lock_once
        # 下一次同一 context 的寫入可獲得有效鎖，這時才可安全清除原組字。
        press(ord("A"))
        press(0x1B)
        assert store.content() == ("日末" if committed else "末"), store.content()
    elif regression == "long-anchor-rejected":
        host_edit(0, 0, "原末")
        host_selection(0, 1)
        for key in "ZZZ":
            press(ord(key))
        store.reject_selection_once = True
        press(ord("1"))
        assert store.content() == "原末" and not store.reject_selection_once
        candidate_window()
        press(ord("1"))
        expected = "長" * 30 + "\n第二行"
        assert (store.content(), store.start, store.end) == (expected + "末", len(expected), len(expected)), (
            store.content(), store.start, store.end)
    elif regression in ("layout-show", "layout-show-menu"):
        hr, ui_manager = t.query(manager, t.guid("ea1ea135-19df-11d7-a6d2-00065b84435c"))
        t.checked("Query UI manager", hr)
        store.layout_origin = (400, 260)
        press(0x73 if regression == "layout-show-menu" else ord("A"))
        behavior = candidate_behavior(ui_manager, ui_sink.opened[-1])
        t.checked("Host returns rendering", t.call(behavior, 5, [t.LONG], 1))
        window = candidate_window()
        first, updated = Rect(), Rect()
        assert u.GetWindowRect(window, c.byref(first))
        t.checked("Host resumes rendering", t.call(behavior, 5, [t.LONG], 0))
        store.layout_origin = (400, 300)
        t.checked("Host returns rendering after scrolling", t.call(behavior, 5, [t.LONG], 1))
        assert u.GetWindowRect(window, c.byref(updated))
        assert (updated.left, updated.top) == (first.left, first.top + 40)
        hr, layout_owner = t.query(context, t.guid("b23eb630-3e1c-11d3-a745-0050040ab407"))
        t.checked("Query context owner services", hr)
        t.checked("Report unchanged layout", t.call(layout_owner, 3, []))
        pump_messages()
        assert u.GetWindowRect(window, c.byref(updated))
        assert (updated.left, updated.top) == (first.left, first.top + 40)
        t.release(layout_owner)
        t.release(behavior)
        t.release(ui_manager)
    elif regression in ("pages", "retry-ui", "stale-ui"):
        hr, ui_manager = t.query(manager, t.guid("ea1ea135-19df-11d7-a6d2-00065b84435c"))
        t.checked("Query UI manager", hr)
        if regression == "pages":
            press(ord("T"))
            behavior = candidate_behavior(ui_manager, ui_sink.opened[-1])
            pages = (t.DWORD * 2)(0, 3)
            t.checked("Set host pages", t.call(behavior, 13, [c.POINTER(t.DWORD), t.DWORD], pages, 2))
            t.checked("Select third candidate", t.call(behavior, 15, [t.DWORD], 2))
            press(ord("1"))
            assert store.content() == "甲", f"顯示第一列卻上屏 {store.content()!r}"
        elif regression == "retry-ui":
            for slot, expected in ((16, "日"), (17, "日")):
                press(ord("A"))
                behavior = candidate_behavior(ui_manager, ui_sink.opened[-1])
                store.defer_write_once = True
                t.checked("Request candidate action", t.call(behavior, slot, []))
                store.grant_deferred_write()
                pump_messages()
                assert store.content() == expected
                t.release(behavior)
            behavior = None
        else:
            press(ord("A"))
            behavior = candidate_behavior(ui_manager, ui_sink.opened[-1])
            press(0x1B)
            press(ord("T"))
            for slot, types, args in ((15, [t.DWORD], [0]), (16, [], []), (17, [], [])):
                assert t.call(behavior, slot, types, *args) < 0, "舊候選物件可操作新組字"
            assert store.content() == "廿"
            press(0x1B)
        t.release(behavior)
        t.release(ui_manager)
    elif regression == "retry-mouse":
        press(ord("A"))
        store.defer_write_once = True
        window = candidate_window()
        click(window, 16, 16)
        store.grant_deferred_write()
        pump_messages()
        assert store.content() == "日" and store.write_count == 2
        assert not u.IsWindowVisible(window)
    elif regression == "long":
        for key in "ZZZ":
            press(ord(key))
        store.reject_next_insert = True
        press(ord("1"))
        assert store.content() == "" and not store.reject_next_insert
        candidate_window()
        press(ord("1"))
        expected = "長" * 30 + "\n第二行"
        assert store.content() == expected
        for key in "ZZZ":
            press(ord(key))
        window = candidate_window()
        store.fail_after_insert = True
        press(ord("1"))
        assert store.content() == expected * 2 and not store.fail_after_insert
        assert not u.IsWindowVisible(window)
        assert (event(4, ord("1")), event(6, ord("1"))) == (0, 0)
        assert store.content() == expected * 2
    elif regression == "worksheet-anchor":
        pump_messages()
        hr, layout_owner = t.query(context, t.guid("b23eb630-3e1c-11d3-a745-0050040ab407"))
        t.checked("Query context owner services", hr)

        def report_layout():
            t.checked("Report worksheet layout", t.call(layout_owner, 3, []))
            pump_messages()

        formula = (145, 60)
        cell = (185, 135)
        store.layout_origin = formula
        press(ord("A"))
        assert store.content() == "日"
        assert not candidate_window(allow_hidden=True), "首次候選不應出現在公式列"
        store.layout_origin = cell
        report_layout()
        rect = Rect()
        assert u.GetWindowRect(candidate_window(), c.byref(rect))
        assert rect.left == cell[0] and rect.top >= cell[1] + 20, "候選應首次顯示在儲存格旁"
        press(0x20)
        assert not candidate_window(allow_hidden=True) and store.content() == "日"

        store.layout_origin = formula
        press(ord("A"))
        press(0x1B)
        report_layout()
        assert not candidate_window(allow_hidden=True) and store.content() == "日"

        press(ord("A"))
        deadline = time.monotonic() + 0.8
        while not candidate_window(allow_hidden=True) and time.monotonic() < deadline:
            pump_messages()
            time.sleep(0.01)
        assert u.GetWindowRect(candidate_window(), c.byref(rect))
        assert rect.top < cell[1], "沒有新佈局時應使用公式列座標"
        press(0x1B)
        t.release(layout_owner)
    elif regression == "initial-layout":
        def wait_visible():
            deadline = time.monotonic() + .8
            while not candidate_window(allow_hidden=True) and time.monotonic() < deadline:
                pump_messages()
                time.sleep(.003)
            rect = Rect()
            assert u.GetWindowRect(candidate_window(), c.byref(rect))
            return rect

        store.layout_origin = (165, 130)
        press(ord("T"))
        window = candidate_window()  # 未泵訊息，可靠位置須即時顯示
        store.layout_origin = None
        press(0x28)
        press(0x28)
        assert candidate_window() == window
        press(0x1B)

        # 無版面通知時，計時器到期仍須重讀組字起點。
        press(ord("A"))
        assert not candidate_window(allow_hidden=True)
        press(ord("A"))
        assert not candidate_window(allow_hidden=True)
        store.layout_origin = (173, 124)
        assert wait_visible().left == 173
        press(0x1B)

        store.layout_origin = None
        press(ord("A"))
        assert not candidate_window(allow_hidden=True)
        wait_visible()
        press(0x1B)
        press(ord("A"))
        press(0x1B)
        time.sleep(.09)
        pump_messages()
        assert not candidate_window(allow_hidden=True), "取消後唔應彈出候選窗"

        store.layout_origin = (151, 350)  # 非空，但喺焦點視窗以外
        press(ord("A"))
        assert not candidate_window(allow_hidden=True), "首次顯示用咗視窗外嘅過時座標"
        store.layout_origin = (155, 125)
        assert wait_visible().left == 155
        press(0x1B)
    elif regression in ("proxy-backspace", "proxy-position"):
        child = u.CreateWindowExW(0, "STATIC", "", 0x50000000,
                                  20, -670, 360, 22, hwnd, None, None, None)
        assert child
        u.SetFocus(child)
        assert u.GetFocus() == child
        store.layout_origin = (122, -568)
        press(ord("A"))
        if regression == "proxy-position":
            assert not candidate_window(allow_hidden=True), "採用咗主窗以外嘅代理座標"
            time.sleep(.10)
            pump_messages()
            actual = Rect()
            assert u.GetWindowRect(candidate_window(), c.byref(actual))
            assert 100 <= actual.left < 580 and 100 <= actual.top < 330, actual.top
        else:
            first = store.content()
            press(ord("A"))
            assert event(4, 8) == 1
            assert store.content() != first, "試探回呼唔應直接改碼"
            pump_messages()
            assert store.content() == first, "只有試探回呼時漏咗退格"
            press(ord("A"))
            press(8)
            pump_messages()
            assert store.content() == first, "正常派送時重複退格"
            press(ord("A"))
            press(ord("A"))
            assert event(4, 8) and event(4, 8)
            pump_messages()
            assert store.content() == first, "連續退格必須逐次處理"
            assert event(4, 8) == 1
            press(0x1B)
            press(ord("A"))
            pump_messages()
            assert store.content() == first, "舊組字事件影響新組字"
        press(0x1B)
        u.SetFocus(hwnd)
        u.DestroyWindow(child)
    elif regression == "late-layout":
        store.layout_origin = (165, 200)
        press(ord("A"))
        win = candidate_window()
        rect = Rect()
        assert u.GetWindowRect(win, c.byref(rect))
        y = rect.top
        original = store.content()
        assert event(4, 8)
        pump_messages()
        assert store.content() == original, "正常焦點唔應靠試探回呼退格"
        store.layout_origin = (165, 150)
        time.sleep(.10)
        pump_messages()
        assert u.GetWindowRect(win, c.byref(rect)) and rect.top == y
        press(ord("A"))
        assert u.GetWindowRect(win, c.byref(rect)) and rect.top == y - 50, (rect.top, y)
        store.layout_origin = (165, 200)
        press(ord("A"))
        assert u.GetWindowRect(win, c.byref(rect)) and rect.top == y
        press(0x1B)
    elif regression == "zero-size-focus":
        # XAML InputSite 可接收焦點，但自身並不佔用畫面空間。
        child = u.CreateWindowExW(0, "STATIC", "", 0x50000000,
                                  16, 16, 0, 0, hwnd, None, None, None)
        assert child
        u.SetFocus(child)
        assert u.GetFocus() == child
        bounds = Rect()
        assert u.GetWindowRect(child, c.byref(bounds))
        assert (bounds.left, bounds.top) == (bounds.right, bounds.bottom)

        store.layout_origin = (165, 130)  # 合法座標在宿主視窗內，但不與 0×0 子視窗相交。
        press(ord("A"))
        candidate = candidate_window(allow_hidden=True)
        assert candidate, "0×0 焦點子視窗唔應拒絕同一宿主視窗內嘅座標"
        actual = Rect()
        assert u.GetWindowRect(candidate, c.byref(actual))
        assert actual.left == 165 and actual.top >= 150
        press(0x1B)

        store.layout_origin = (165, 350)  # 宿主視窗外的舊座標仍須拒絕。
        press(ord("A"))
        assert not candidate_window(allow_hidden=True), "唔應採用宿主視窗外嘅座標"
        press(0x1B)
        u.SetFocus(hwnd)
        u.DestroyWindow(child)
    elif regression == "anchor":
        hr, layout_owner = t.query(context, t.guid("b23eb630-3e1c-11d3-a745-0050040ab407"))
        t.checked("Query context owner services", hr)

        def update_layout(label):
            t.checked(label, t.call(layout_owner, 3, []))
            pump_messages()

        press(ord("A"))
        assert not candidate_window(allow_hidden=True), "未取得版面便顯示後備位置"
        anchored, updated, scrolled = Rect(), Rect(), Rect()
        store.layout_origin = (400, 260)
        update_layout("Host reports caret layout")
        window = candidate_window()
        assert u.GetWindowRect(window, c.byref(anchored))
        assert anchored.left == 400 and anchored.top >= 280, "首次顯示未使用新座標"
        press(ord("A"))
        update_layout("Host reports longer preedit layout")
        assert u.GetWindowRect(window, c.byref(updated))
        assert (updated.left, updated.top) == (anchored.left, anchored.top), "候選跟隨後續字碼"
        store.layout_origin = (400, 300)
        update_layout("Host reports scrolling")
        t.release(layout_owner)
        assert u.GetWindowRect(window, c.byref(scrolled))
        assert (scrolled.left, scrolled.top) == (anchored.left, anchored.top + 40)
    elif regression == "f4":
        cycle_scheme(3)
        press(0x73)
        assert candidate_window()
        press(0x73)
        for key in "NGO":
            press(ord(key))
        assert store.content() == "ngo", "開啟設定後遺失粵拼模式"
        press(0x1B)
    elif ui_less:
        hr, ui_manager = t.query(manager, t.guid("ea1ea135-19df-11d7-a6d2-00065b84435c"))
        t.checked("Query UI manager", hr)
        if not ui_sink.opened:
            raise RuntimeError("中英提示未與宿主協商顯示")
        toast_id = ui_sink.opened[-1]
        toast = t.PTR()
        t.checked("Get mode UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], toast_id, c.byref(toast)))
        hr, reading = t.query(toast, t.guid("ea1ea139-19df-11d7-a6d2-00065b84435c"))
        t.checked("Query standard reading UI", hr)
        assert toast_id in ui_sink.updated
        source_context = t.PTR()
        t.checked("Get reading context", t.call(reading, 8, [t.PPTR], c.byref(source_context)))
        assert source_context.value == context.value
        t.release(source_context)
        label = t.PTR()
        t.checked("Read mode text for host drawing", t.call(reading, 9, [t.PPTR], c.byref(label)))
        t.release(reading)
        oleauto = c.WinDLL("oleaut32")
        oleauto.SysStringLen.argtypes = [t.PTR]
        oleauto.SysStringLen.restype = t.ULONG
        oleauto.SysFreeString.argtypes = [t.PTR]
        description = c.wstring_at(label, oleauto.SysStringLen(label))
        oleauto.SysFreeString(label)
        if description != "中":
            raise RuntimeError("宿主收到的中英提示不正確")
        hr, invalid = t.query(toast, t.guid("ea1ea138-19df-11d7-a6d2-00065b84435c"))
        if hr >= 0 or invalid:
            raise RuntimeError("中英提示被錯誤當作候選清單")
        t.release(toast)
        deadline = time.monotonic() + 3
        while toast_id not in ui_sink.closed and time.monotonic() < deadline:
            message = Message()
            while u.PeekMessageW(c.byref(message), None, 0, 0, 1):
                u.DispatchMessageW(c.byref(message))
            time.sleep(0.01)
        if toast_id not in ui_sink.closed:
            raise RuntimeError("中英提示未在限時後結束")
        for expected in ("簡", "繁"):
            previous_opened = len(ui_sink.opened)
            ctrl_slash()
            if len(ui_sink.opened) != previous_opened + 1:
                raise RuntimeError("繁簡提示未與宿主協商顯示")
            toast_id = ui_sink.opened[-1]
            toast = t.PTR()
            t.checked("Get simplification toast", t.call(ui_manager, 6, [t.DWORD, t.PPTR], toast_id, c.byref(toast)))
            label = t.PTR()
            t.checked("Get toast description", t.call(toast, 3, [t.PPTR], c.byref(label)))
            description = c.wstring_at(label, oleauto.SysStringLen(label))
            oleauto.SysFreeString(label)
            t.release(toast)
            if description != expected:
                raise RuntimeError(f"宿主收到的繁簡提示應為 {expected}")
        deadline = time.monotonic() + 3
        while toast_id not in ui_sink.closed and time.monotonic() < deadline:
            message = Message()
            while u.PeekMessageW(c.byref(message), None, 0, 0, 1):
                u.DispatchMessageW(c.byref(message))
            time.sleep(0.01)
        if toast_id not in ui_sink.closed:
            raise RuntimeError("繁簡提示未在限時後結束")
        previous_opened = len(ui_sink.opened)
        previous_updates = len(ui_sink.updated)
        press(0x41)
        if len(ui_sink.opened) != previous_opened + 1:
            raise RuntimeError("無介面模式未通知宿主候選已開啟")
        if ui_sink.opened[-1] not in ui_sink.updated[previous_updates:]:
            raise RuntimeError("無介面模式未通知宿主讀取首次候選內容")
        element = t.PTR()
        t.checked("Get UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(element)))
        hr, behavior = t.query(element, t.guid("85fad185-58ce-497a-9460-355366b64b9a"))
        t.checked("Query candidate behavior", hr)
        count = t.DWORD()
        t.checked("Get candidate count", t.call(behavior, 9, [c.POINTER(t.DWORD)], c.byref(count)))
        if count.value != 2:
            raise RuntimeError("宿主收到的候選數量不正確")
        for expected in ("簡", "繁"):
            ctrl_slash()
            toast = t.PTR()
            t.checked("Get composing toast", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(toast)))
            label = t.PTR()
            t.checked("Get composing toast description", t.call(toast, 3, [t.PPTR], c.byref(label)))
            description = c.wstring_at(label, oleauto.SysStringLen(label))
            oleauto.SysFreeString(label)
            t.release(toast)
            if description != expected or store.content() != "日":
                raise RuntimeError("組字中的繁簡提示或文字不正確")
        document_from_element = t.PTR()
        t.checked("Candidate document", t.call(behavior, 8, [t.PPTR], c.byref(document_from_element)))
        t.release(document_from_element)
        t.checked("Select second candidate", t.call(behavior, 15, [t.DWORD], 1))
        t.checked("Finalize candidate", t.call(behavior, 16, []))
        t.release(behavior)
        t.release(element)
        if store.content() != "曰" or not ui_sink.closed:
            raise RuntimeError("無介面模式未提交或結束宿主候選")
        press(0x41)
        element = t.PTR()
        t.checked("Get next UI element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(element)))
        hr, behavior = t.query(element, t.guid("85fad185-58ce-497a-9460-355366b64b9a"))
        t.checked("Query next behavior", hr)
        t.checked("Abort composition", t.call(behavior, 17, []))
        t.release(behavior)
        t.release(element)
        if store.content() != "曰":
            raise RuntimeError("宿主取消候選後未清除字根")
        previous_opened = len(ui_sink.opened)
        previous_updates = len(ui_sink.updated)
        press(0x73)
        if len(ui_sink.opened) != previous_opened + 1:
            raise RuntimeError("無介面模式未通知宿主 F4 設定已開啟")
        if ui_sink.opened[-1] not in ui_sink.updated[previous_updates:]:
            raise RuntimeError("無介面模式未通知宿主讀取首次 F4 設定內容")
        element = t.PTR()
        t.checked("Get settings element", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(element)))
        hr, behavior = t.query(element, t.guid("85fad185-58ce-497a-9460-355366b64b9a"))
        t.checked("Query settings behavior", hr)
        t.checked("Get setting count", t.call(behavior, 9, [c.POINTER(t.DWORD)], c.byref(count)))
        if count.value != 8:
            raise RuntimeError("宿主未收到八項 F4 設定")
        oleauto = c.WinDLL("oleaut32")
        oleauto.SysStringLen.argtypes = [t.PTR]
        oleauto.SysStringLen.restype = t.ULONG
        oleauto.SysFreeString.argtypes = [t.PTR]
        expected_settings = ("繁簡　繁", "字集　香港字", "字形　半形", "標點　.,",
                             "模糊音　開", "預設模式　英", "輸入方案　倉頡", "智能組句　關")
        for index, expected in enumerate(expected_settings):
            value = t.PTR()
            t.checked("Get setting", t.call(behavior, 11, [t.DWORD, t.PPTR], index, c.byref(value)))
            text = c.wstring_at(value, oleauto.SysStringLen(value))
            oleauto.SysFreeString(value)
            if text != expected:
                raise RuntimeError(f"F4 設定列預期 {expected}，實際 {text}")
        t.checked("Select setting", t.call(behavior, 15, [t.DWORD], 0))
        t.checked("Toggle setting", t.call(behavior, 16, []))
        document_from_element = t.PTR()
        t.checked("Settings document after toggle", t.call(behavior, 8, [t.PPTR], c.byref(document_from_element)))
        t.release(document_from_element)
        t.release(behavior)
        t.release(element)
        press(0x73)
        t.release(ui_manager)
        print("PASS: 真實 TSF UIElement 管理員與無介面宿主完成選字及取消。", flush=True)
    else:
        reference = Rect()
        if not u.GetWindowRect(visible_toast("中"), c.byref(reference)):
            raise OSError(c.get_last_error(), "無法取得中英提示位置")
        for label in ("簡", "繁"):
            ctrl_slash()
            toast = visible_toast(label)
            actual = Rect()
            if not u.GetWindowRect(toast, c.byref(actual)):
                raise OSError(c.get_last_error(), "無法取得繁簡提示位置")
            if (actual.left, actual.top, actual.right, actual.bottom) != (reference.left, reference.top, reference.right, reference.bottom):
                raise RuntimeError("繁簡提示位置或大小與中英提示不一致")
        if event(4, 0xC0) != 0 or event(6, 0xC0) != 0:
            raise RuntimeError("半形英式標點的反引號應交給宿主")
        cycle_scheme(3)
        visible_toast("粵拼模式")
        cycle_scheme()
        visible_toast("倉頡模式")
        if store.content():
            raise RuntimeError("切換空白粵拼方案時不應上屏")
        cycle_scheme(3)
        visible_toast("粵拼模式")
        for key in "NGO":
            press(ord(key))
        if store.content() != "ngo":
            raise RuntimeError("粵拼碼未顯示在組字中")
        candidate_window()
        press(0x1B)
        if store.content():
            raise RuntimeError("Escape 應清除未完成的粵拼")
        cycle_scheme()
        visible_toast("倉頡模式")
        print("PASS: F4 切換粵拼及倉頡時顯示方案提示，Escape 清除未完成的字碼。", flush=True)
        press(0x41)
        press(0xC0)
        if store.content() != "日":
            raise RuntimeError("組字中的反引號不應切換倉頡或輸入標點")
        for label in ("簡", "繁"):
            ctrl_slash()
            toast = visible_toast(label)
            if store.content() != "日":
                raise RuntimeError("組字中切換繁簡時，字碼不應提交或消失")
            candidate_rect, toast_rect = Rect(), Rect()
            assert u.GetWindowRect(candidate_window(), c.byref(candidate_rect))
            assert u.GetWindowRect(toast, c.byref(toast_rect))
            assert (
                toast_rect.right <= candidate_rect.left or toast_rect.left >= candidate_rect.right
                or toast_rect.bottom <= candidate_rect.top or toast_rect.top >= candidate_rect.bottom
            ), "狀態提示與候選窗重疊"
        before = store.write_count
        click(candidate_window(), 16, 16)
        if store.content() != "日" or store.write_count - before != 1:
            raise RuntimeError("左鍵點擊候選時未提交一次完整文字")
        press(0x41)
        click(hwnd, 5, 5)
        if store.content() != "日":
            raise RuntimeError("點擊候選窗外時未取消未完成字根")
        for _ in range(3):
            press(0x5a)
        before = store.write_count
        click(candidate_window(), 16, 16)
        expected = "長" * 30 + "\n第二行"
        if store.content() != "日" + expected or not store.wrote_payload_once(before, expected):
            raise RuntimeError("滑鼠選取長文時未以一次寫入完整上屏")
        print("PASS: 滑鼠點擊候選與框外取消；長文多行一次完整寫入。", flush=True)

        before = store.write_count
        press(0x73)  # F4
        menu = candidate_window()
        label = c.create_unicode_buffer(512)
        u.GetWindowTextW(menu, label, len(label))
        original_label = label.value
        click(menu, 16, 16)
        u.GetWindowTextW(menu, label, len(label))
        if not u.IsWindowVisible(menu) or label.value == original_label:
            raise RuntimeError("點擊 F4 選單內的選項應切換設定並保留選單")
        click(menu, 16, 16)  # 還原繁簡選項。
        click(hwnd, 5, 5)
        if u.IsWindowVisible(menu) or store.write_count != before:
            raise RuntimeError("點擊 F4 選單外應關閉選單且不寫入文字")
        press(0x73)
        menu = candidate_window()
        t.checked("F4 focus loss", t.call(sink, 3, [t.LONG], 0))
        if u.IsWindowVisible(menu):
            raise RuntimeError("F4 選單失去焦點後仍顯示")
        t.checked("Return to the test control", t.call(sink, 3, [t.LONG], 1))
        print("PASS: F4 點擊內部切換，點擊外部或失去焦點即關閉。", flush=True)

        cycle_scheme(3)
        visible_toast("粵拼模式")

        def enter_jyutping():
            before = store.content()
            for key in "NGO":
                press(ord(key))
            if store.content() != before + "ngo":
                raise RuntimeError("完成或取消組字後應繼續使用粵拼方案")

        for key, suffix in ((0x20, "我"), (0x31, "我"), (0x0D, "ngo"), (0x1B, "")):
            before = store.content()
            enter_jyutping()
            press(key)
            if store.content() != before + suffix:
                raise RuntimeError(f"粵拼提交或取消的文字結果不正確 {key:#x}")
        before = store.content()
        enter_jyutping()
        click(candidate_window(), 16, 16)
        if store.content() != before + "我":
            raise RuntimeError("滑鼠選取粵拼候選後未正確上屏")
        before = store.content()
        enter_jyutping()
        click(hwnd, 5, 5)
        if store.content() != before:
            raise RuntimeError("點擊候選框外時未取消粵拼")
        enter_jyutping()
        press(0x1B)
        cycle_scheme()
        visible_toast("倉頡模式")
        print("PASS: 粵拼用鍵盤或滑鼠選字、提交原碼或取消後均保留方案。", flush=True)

        before = store.content()
        store.defer_write_once = True
        press(0x41)
        assert store.deferred_lock and store.content() == before, "宿主應先延後編輯鎖"
        result = t.HR()
        flags, store.deferred_lock = store.deferred_lock, 0
        t.checked("Grant deferred edit lock", store.request_lock(store.ptr, flags, c.pointer(result)))
        t.checked("Deferred edit should run", result.value)
        deadline = time.monotonic() + 2
        while store.content() == before and time.monotonic() < deadline:
            message = Message()
            while u.PeekMessageW(c.byref(message), None, 0, 0, 1):
                u.DispatchMessageW(c.byref(message))
            time.sleep(0.01)
        assert not store.defer_write_once, "未重現宿主拒絕同步編輯鎖"
        assert store.content() == before + "日", "非同步重試應只寫入一次"
        candidate_window()
        press(0x1B)
        assert store.content() == before
        print("PASS: 拒絕第一次同步鎖後，TSF 重試一次並恢復候選。", flush=True)

    if regression:
        print(f"PASS: TSF 回歸測試 {regression}", flush=True)
    else:
        verify_input_modes(store, press, ui_less, manager, ui_sink, candidate_window)

    t.release(sink)
    t.checked("Deactivate text service", t.call(processor, 4, []))
    if source:
        t.checked("Unadvise UI sink", t.call(source, 4, [t.DWORD], sink_cookie.value))
        t.release(source)
    t.checked("Clear focus", t.call(manager, 8, [t.PTR], None))
    t.checked("Pop", t.call(document, 5, [t.DWORD], 1))
    u.DestroyWindow(hwnd)
    t.release(context)
    t.release(document)
    t.checked("Deactivate", t.call(manager, 4, []))
    t.release(processor)
    t.release(manager)
    t.release(factory)
    ole.CoUninitialize()
    dll.DllCanUnloadNow.restype = t.HR
    if dll.DllCanUnloadNow() != 0:
        raise RuntimeError("測試後仍有未釋放的輸入法物件")
    if not k.FreeLibrary(dll._handle):
        raise OSError(c.get_last_error(), "無法釋放測試 DLL")
    u.CloseDesktop(desktop)


def verify_input_modes(store, press, ui_less, manager, ui_sink, candidate_window):
    before = store.content()
    press(0x73)
    press(0x37)  # 倉頡 → 速成
    press(0x73)
    press(ord("O"))
    press(ord("F"))
    if ui_less:
        hr, ui_manager = t.query(manager, t.guid("ea1ea135-19df-11d7-a6d2-00065b84435c"))
        t.checked("Query UI manager", hr)
        def finalize_quick(index):
            element = t.PTR()
            t.checked("Get Quick candidates", t.call(ui_manager, 6, [t.DWORD, t.PPTR], ui_sink.opened[-1], c.byref(element)))
            hr, behavior = t.query(element, t.guid("85fad185-58ce-497a-9460-355366b64b9a"))
            t.checked("Query Quick candidate behavior", hr)
            pages = (t.DWORD * 2)()
            count = t.DWORD()
            t.checked("Quick pages", t.call(behavior, 12, [c.POINTER(t.DWORD), t.DWORD, c.POINTER(t.DWORD)], pages, 2, c.byref(count)))
            assert (list(pages), count.value) == ([0, 9], 2)
            t.checked("Select Quick candidate", t.call(behavior, 15, [t.DWORD], index))
            t.checked("Finalize Quick candidate", t.call(behavior, 16, []))
            t.release(behavior)
            t.release(element)

        finalize_quick(7)
        assert store.content() == before + "件", store.content()[len(before):]
        press(ord("O"))
        press(ord("F"))
        finalize_quick(9)
        t.release(ui_manager)
        assert store.content() == before + "件第十个自订候选\n第二行", store.content()[len(before):]
    else:
        label = c.create_unicode_buffer(512)
        u.GetWindowTextW(candidate_window(), label, len(label))
        assert "1. 你" in label.value and "9. 加長候選..." in label.value
        press(ord("9"))
        assert store.content() == before + "加長候選文字"
    before = store.content()
    press(0x73)
    press(0x37)  # 速成 → 筆劃
    press(0x73)
    for key in (0x69, ord("I"), ord("O"), 0x66, 0x65, 0x69, 0x64):
        press(key)
    assert store.content() == before + "丿丨丿＊乛丿丶"
    press(ord("1"))
    assert store.content() == before + "你"
    print("PASS: 速成九候選、完整詞條上屏及筆劃小鍵盤通配。", flush=True)

def run_cases(dll, regression):
    failures = []

    def run(ui_less):
        try:
            worker(dll, ui_less, regression)
        except BaseException as exc:
            failures.append(exc)

    modes = (False, True) if not regression else (
        regression in ("pages", "retry-ui", "stale-ui", "layout-show", "layout-show-menu"),
    )
    for ui_less in modes:
        thread = threading.Thread(target=run, args=(ui_less,))
        thread.start()
        thread.join(30)
        if thread.is_alive():
            raise RuntimeError("隔離桌面測試逾時")
        if failures:
            raise failures[0]


def main():
    source = Path(sys.argv[1]).resolve()
    regression = sys.argv[sys.argv.index("--regression") + 1] if "--regression" in sys.argv else None
    if "--worker" in sys.argv:
        run_cases(source, regression)
        return
    project = Path(__file__).resolve().parent.parent
    work = project / "work"
    work.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="tsf-mouse-", dir=work) as name:
        root = Path(name)
        dictionaries = root / "data" / "dictionaries"
        dictionaries.mkdir(parents=True)
        (root / "outputs").mkdir()
        (dictionaries / "cangjie3.dict.yaml").write_text(
            "---\n...\n日\ta\n曰\ta\n你\tonf\n他\tof\n另\tonf\n吾\tonf\n仰\tonf\n任\tonf\n伙\tonf\n件\tonf\n"
            + ("甲\tt\n乙\tt\n丙\tt\n丁\tt\n明\taa\n" if regression else ""),
            encoding="utf-8",
        )
        (dictionaries / "custom.dict.yaml").write_text(
            "---\n...\n" + "長" * 30 + "\\n第二行\tzzz\n加長候選文字\tof\n第十個自訂候選\\n第二行\tofb\n",
            encoding="utf-8",
        )
        (dictionaries / "common-rank.txt").write_text("你\n", encoding="utf-8")
        (dictionaries / "stroke.dict.yaml").write_text("...\n你\tpspzzpn\n", encoding="utf-8")
        shutil.copytree(project / "assets" / "templates" / "t2s", dictionaries / "t2s")
        # 固定第一候選，將公用字庫的排序驗證留給實際字庫測試。
        (dictionaries / "jyut6ping3.chars.dict.csv.json").write_text('{"我":{"ngo5":"預設"}}', encoding="utf-8")
        dll = root / "outputs" / "rust_ime_fixture.dll"
        shutil.copy2(source, dll)
        # 讓宿主程序先結束，Windows 便能釋放測試 DLL，再由父程序清理目錄。
        subprocess.run([sys.executable, str(Path(__file__).resolve()), str(dll), "--worker", *sys.argv[2:]],
                       check=True, timeout=75)


if __name__ == "__main__":
    main()
