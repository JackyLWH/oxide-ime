"""用隔離字庫測試 TSF 的密碼輸入範圍。"""
import ctypes as c
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
import tsf_real_store_test as t


INPUT_SCOPE = t.guid("1713dd5a-68e7-4a5b-9af6-592a595c778d")
IID_INPUT_SCOPE = t.guid("fde1eaee-6924-4cdf-91e7-da38cff5559d")
IID_COMPARTMENT_MGR = t.guid("7dcf57ac-18ad-438b-824d-979bffb74b7c")
KEYBOARD_DISABLED = t.guid("71a5b253-1951-466b-9fbc-9c8808fa84f2")


class Attribute(c.Structure):
    _fields_ = [("id", t.Guid), ("overlap", t.DWORD), ("value", t.Variant)]


class ScopedStore(t.MemoryTextStore):
    def __init__(self, ole):
        super().__init__()
        self.ole = ole
        self.scopes = [0]
        self.wants_scope = False
        self.scope_requests = 0
        self.scope_locks_denied = 0
        self.refuse_scope_lock = False
        self.refuse_scope_value = False
        self.reads = 0
        self.scope_refs = 1

        @t.WIN(t.HR, t.PTR, c.POINTER(t.Guid), t.PPTR)
        def query(this, iid, out):
            out[0] = None
            if bytes(iid.contents) not in (bytes(t.IUNKNOWN), bytes(IID_INPUT_SCOPE)):
                return t.E_NOINTERFACE
            out[0] = this
            self.scope_refs += 1
            return t.S_OK

        @t.WIN(t.ULONG, t.PTR)
        def add_ref(_):
            self.scope_refs += 1
            return self.scope_refs

        @t.WIN(t.ULONG, t.PTR)
        def release(_):
            self.scope_refs -= 1
            return self.scope_refs

        @t.WIN(t.HR, t.PTR, t.PPTR, c.POINTER(t.ULONG))
        def get_input_scopes(_, out, count):
            self.scope_requests += 1
            data = (t.LONG * len(self.scopes))(*self.scopes)
            out[0] = self.ole.CoTaskMemAlloc(c.sizeof(data))
            c.memmove(out[0], data, c.sizeof(data))
            count[0] = len(data)
            return t.S_OK

        self.scope_methods = (query, add_ref, release, get_input_scopes)
        self.scope_table = (t.PTR * 8)(*(c.cast(fn, t.PTR) for fn in self.scope_methods))
        self.scope_obj = t.Obj(self.scope_table)

        signature = [t.ULONG, c.POINTER(t.Guid)]
        self.override(18, [t.DWORD, *signature], self.request_supported)
        self.override(19, [t.LONG, *signature, t.DWORD], self.request_at_position)
        self.override(22, [t.ULONG, c.POINTER(Attribute), c.POINTER(t.ULONG)], self.retrieve)

    def override(self, slot, params, method):
        callback = t.WIN(t.HR, t.PTR, *params)(method)
        self.callbacks.append(callback)
        self.table[slot] = c.cast(callback, t.PTR)

    def request_supported(self, _, flags, count, attrs):
        self.wants_scope = bool(attrs) and any(bytes(attrs[index]) == bytes(INPUT_SCOPE) for index in range(count))
        return t.S_OK

    def request_at_position(self, this, position, count, attrs, flags):
        return self.request_supported(this, flags, count, attrs)

    def retrieve(self, _, count, attrs, fetched):
        fetched[0] = 0
        if self.wants_scope and self.refuse_scope_value:
            self.wants_scope = False
            return c.c_int32(0x80004005).value
        if self.wants_scope and count:
            attrs[0].id = INPUT_SCOPE
            attrs[0].overlap = 0
            attrs[0].value.kind = 13  # VT_UNKNOWN
            attrs[0].value.data.storage[0] = c.addressof(self.scope_obj)
            self.scope_refs += 1
            fetched[0] = 1
        self.wants_scope = False
        return t.S_OK

    def get_text(self, *args):
        self.reads += 1
        return super().get_text(*args)

    def request_lock(self, this, flags, session):
        if self.refuse_scope_lock and flags & 7 == 3:  # TS_LF_SYNC | TS_LF_READ
            self.scope_locks_denied += 1
            session[0] = c.c_int32(0x80040208).value  # TS_E_SYNCHRONOUS
            return t.S_OK
        return super().request_lock(this, flags, session)


def fixture(dll):
    ole = c.WinDLL("ole32")
    ole.CoInitializeEx.argtypes = [t.PTR, t.DWORD]
    ole.CoInitializeEx.restype = t.HR
    ole.CoCreateInstance.argtypes = [c.POINTER(t.Guid), t.PTR, t.DWORD, c.POINTER(t.Guid), t.PPTR]
    ole.CoCreateInstance.restype = t.HR
    ole.CoRegisterClassObject.argtypes = [c.POINTER(t.Guid), t.PTR, t.DWORD, t.DWORD, c.POINTER(t.DWORD)]
    ole.CoTaskMemAlloc.argtypes = [c.c_size_t]
    ole.CoTaskMemAlloc.restype = t.PTR
    t.checked("CoInitializeEx", ole.CoInitializeEx(None, 2))

    lib = c.WinDLL(str(dll))
    lib.DllGetClassObject.argtypes = [c.POINTER(t.Guid), c.POINTER(t.Guid), t.PPTR]
    lib.DllGetClassObject.restype = t.HR
    factory = t.PTR()
    t.checked("DLL factory", lib.DllGetClassObject(c.byref(t.OUR_CLSID), c.byref(t.ICLASSFACTORY), c.byref(factory)))
    proxy = t.FactoryProxy(factory)
    registration = t.DWORD()
    t.checked("Process-local factory", ole.CoRegisterClassObject(c.byref(t.OUR_CLSID), proxy.ptr, 1, 1, c.byref(registration)))

    manager = t.create_com(ole, "529a9e6b-6587-4f23-ab9e-9c7d683e3c50", "aa80e801-2021-11d2-93e0-0060b067b86e")
    client = t.DWORD()
    t.checked("Thread manager activation", t.call(manager, 3, [c.POINTER(t.DWORD)], c.byref(client)))

    def document(store):
        doc, context, cookie = t.PTR(), t.PTR(), t.DWORD()
        t.checked("Document", t.call(manager, 5, [t.PPTR], c.byref(doc)))
        t.checked("Context", t.call(doc, 3, [t.DWORD, t.DWORD, t.PTR, t.PPTR, c.POINTER(t.DWORD)],
                                   client.value, 0, store.ptr, c.byref(context), c.byref(cookie)))
        t.checked("Push", t.call(doc, 4, [t.PTR], context))
        return doc, context

    store = ScopedStore(ole)
    doc, context = document(store)

    def focus(target):
        t.checked("Set focus", t.call(manager, 8, [t.PTR], target))

    focus(doc)
    profiles = t.create_com(ole, "33c53a50-f456-4884-b049-85fd643ecfed", "71c6e74c-0f28-11d8-a82a-00065b84435c")
    t.checked("Activate isolated processor", t.call(profiles, 3, [
        t.DWORD, c.c_uint16, c.POINTER(t.Guid), c.POINTER(t.Guid), t.PTR, t.DWORD,
    ], 1, 0x0404, c.byref(t.OUR_CLSID), c.byref(t.PROFILE), None, 0x10000004))
    if not proxy.processor:
        raise RuntimeError("TSF 未建立本程序的文字服務")
    hr, sink = t.query(proxy.processor, t.IKEYEVENTSINK)
    t.checked("Key sink", hr)

    def key(slot, value, target=context):
        eaten = t.LONG()
        result = t.call(sink, slot, [t.PTR, c.c_size_t, c.c_ssize_t, c.POINTER(t.LONG)],
                        target, value, 0, c.byref(eaten))
        if result < 0:
            raise RuntimeError(f"按鍵回呼 {slot} 失敗 {t.hr_text(result)}")
        return eaten.value

    def press(value, handled=1, target=context):
        assert key(4, value, target) == handled, f"按鍵 {value:#x} 的預判結果錯誤"
        assert key(6, value, target) == handled, f"按鍵 {value:#x} 的實際接管結果錯誤"
        if key(5, value, target):
            key(7, value, target)

    def disable_keyboard(disabled):
        hr, compartments = t.query(context, IID_COMPARTMENT_MGR)
        t.checked("Context compartment manager", hr)
        compartment = t.PTR()
        try:
            t.checked("Keyboard disabled compartment", t.call(compartments, 3,
                [c.POINTER(t.Guid), t.PPTR], c.byref(KEYBOARD_DISABLED), c.byref(compartment)))
            value = t.Variant()
            value.kind = 3  # VT_I4
            value.data.storage[0] = int(disabled)
            t.checked("Set keyboard disabled", t.call(compartment, 3,
                [t.DWORD, c.POINTER(t.Variant)], client.value, c.byref(value)))
        finally:
            if compartment:
                t.release(compartment)
            t.release(compartments)

    try:
        key(4, 0x10)
        key(7, 0x10)
        assert key(4, ord("F")) == 1, "字庫測試開始時應處於中文模式"
        for failure in ("refuse_scope_lock", "refuse_scope_value"):
            setattr(store, failure, True)
            press(ord("F"))
            assert store.content() == "火", "無法讀取輸入範圍時應正常組字"
            press(0x1B)
            assert not store.content()
            setattr(store, failure, False)
        assert store.scope_locks_denied, "測試宿主沒有收到同步屬性讀取請求"
        store.defer_write_once = True
        press(ord("F"))
        assert store.deferred_lock
        store.refuse_scope_value = True
        store.grant_deferred_write()
        assert store.content() == "火", "延後寫入時讀取範圍失敗應正常組字"
        store.refuse_scope_value = False
        press(0x1B)
        assert not store.content()
        store.scopes = [0]
        store.defer_write_once = True
        press(ord("F"))
        assert store.deferred_lock, "測試必須先在普通範圍排入未執行的組字"
        store.scopes = [31]
        writes = store.write_count
        store.grant_deferred_write()
        assert store.write_count == writes and not store.content(), "已排入的組字寫進後來標為密碼的範圍"
        for scopes in ([31], [0, 63], [64], [65], [66]):
            store.scopes = scopes
            writes, reads = store.write_count, store.reads
            for value in [ord("F"), 0x73, 0x10, 0x20, 0xBE, 0x08, 0x0D]:
                actual = [key(slot, value) for slot in (4, 6, 5, 7)]
                assert actual == [0, 0, 0, 0], f"密碼範圍 {scopes} 的鍵盤動作仍被接管 {actual}"
            assert store.write_count == writes and store.reads == reads
        assert store.scope_requests, "TSF 沒有讀取宿主公開的 InputScope"
        # 已知密碼標記不得在讀取失敗後繼續沿用。
        store.refuse_scope_value = True
        press(ord("F"))
        press(0x1B)
        store.refuse_scope_value = False
        assert not store.content()
        # 單獨任一標記都不代表目前是密碼欄。
        for scopes, disabled in (([61], False), ([0], True)):
            store.scopes = scopes
            disable_keyboard(disabled)
            press(ord("F"))
            press(0x1B)
            assert not store.content()
        # Chrome 的密碼欄及無痕普通欄都可能回傳 IS_PRIVATE。
        store.scopes = [61]
        disable_keyboard(True)
        reads, writes = store.reads, store.write_count
        for value in (ord("F"), 0x73, 0x10, 0x20, 0xBE, 0x08, 0x0D):
            assert [key(slot, value) for slot in (4, 6, 5, 7)] == [0, 0, 0, 0], \
                "Chrome 式停用鍵盤 context 仍被接管"
        assert (store.reads, store.write_count) == (reads, writes)
        disable_keyboard(False)
        store.defer_write_once = True
        press(ord("F"))
        assert store.deferred_lock
        disable_keyboard(True)
        writes = store.write_count
        store.grant_deferred_write()
        assert store.write_count == writes and not store.content(), "停用鍵盤後仍執行先前排入的組字"
        disable_keyboard(False)
        press(ord("F"))
        press(ord("1"))
        assert store.content() == "火"
        print("PASS: TSF 密碼及 PIN 範圍放行鍵盤、不存取文字，返回編輯欄後續用原模式。", flush=True)
    finally:
        t.release(sink)
        focus(None)
        t.call(doc, 5, [t.DWORD], 1)
        t.release(context)
        t.release(doc)
        t.call(manager, 4, [])
        t.release(proxy.processor)
        t.release(manager)
        t.release(profiles)
        ole.CoRevokeClassObject(registration.value)
        t.release(factory)
        ole.CoUninitialize()


def main():
    source = Path(sys.argv[1] if len(sys.argv) > 1 else t.release_dll()).resolve()
    project = Path(__file__).resolve().parent.parent
    if "--fixture" in sys.argv:
        fixture(source)
        return
    with tempfile.TemporaryDirectory(prefix="tsf-scope-", dir=project / "work") as directory:
        path = Path(directory)
        data = path / "data" / "dictionaries"
        data.mkdir(parents=True)
        (data / "cangjie3.dict.yaml").write_text("---\n...\n火\tf\n", encoding="utf-8")
        (data / "custom.dict.yaml").write_text("---\n...\n", encoding="utf-8")
        dll = path / "outputs" / source.name
        dll.parent.mkdir()
        shutil.copy2(source, dll)
        subprocess.run([sys.executable, str(Path(__file__).resolve()), str(dll), "--fixture"], check=True)


if __name__ == "__main__":
    main()
