"""在獨立程序中，以 Windows 真正的 TSF 管理員與記憶體文字儲存驗證正式 DLL。"""
import ctypes as c
from pathlib import Path
import uuid

HR = c.c_long
DWORD = c.c_uint32
LONG = c.c_int32
ULONG = c.c_uint32
PTR = c.c_void_p
PPTR = c.POINTER(PTR)
WIN = c.WINFUNCTYPE
S_OK = 0
E_NOINTERFACE = c.c_long(0x80004002).value
E_NOTIMPL = c.c_long(0x80004001).value
E_FAIL = c.c_long(0x80004005).value


class Guid(c.Structure):
    _fields_ = [("a", DWORD), ("b", c.c_uint16), ("c", c.c_uint16), ("d", c.c_ubyte * 8)]


class Obj(c.Structure):
    _fields_ = [("vtable", c.POINTER(PTR))]


class Selection(c.Structure):
    _fields_ = [("start", LONG), ("end", LONG), ("active", LONG), ("interim", LONG)]


class Status(c.Structure):
    _fields_ = [("dynamic", DWORD), ("static", DWORD)]


class Change(c.Structure):
    _fields_ = [("start", LONG), ("old_end", LONG), ("new_end", LONG)]


class Run(c.Structure):
    _fields_ = [("count", ULONG), ("kind", LONG)]


def guid(text):
    return Guid.from_buffer_copy(uuid.UUID(text).bytes_le)


def hr_text(hr):
    return f"0x{hr & 0xffffffff:08X}"


def call(obj, index, types, *args):
    raw = c.cast(obj, PTR)
    table = c.cast(raw, c.POINTER(c.POINTER(PTR))).contents
    return WIN(HR, PTR, *types)(table[index])(raw, *args)


def checked(label, hr):
    print(f"{label}: {hr_text(hr)}", flush=True)
    if hr < 0:
        raise RuntimeError(f"{label} failed: {hr_text(hr)}")
    return hr


def query(obj, iid):
    result = PTR()
    hr = call(obj, 0, [c.POINTER(Guid), PPTR], c.byref(iid), c.byref(result))
    if hr < 0:
        return hr, None
    return hr, result


def release(obj):
    if obj:
        return call(obj, 2, [])
    return 0


IUNKNOWN = guid("00000000-0000-0000-c000-000000000046")
ICLASSFACTORY = guid("00000001-0000-0000-c000-000000000046")
ITEXTSTOREACP = guid("28888fe3-c2a0-483a-a3ea-8cb1ce51ff3d")
ITEXTSTOREACPSINK = guid("22d44c94-a419-4542-a272-ae26093ececf")
ITEXTINPUTPROCESSOR = guid("aa80e7f7-2021-11d2-93e0-0060b067b86e")
IKEYEVENTSINK = guid("aa80e7f5-2021-11d2-93e0-0060b067b86e")
OUR_CLSID = guid("4bd0700e-5dd1-4310-a9d2-f3d579d54730")
PROFILE = guid("21a75529-20a1-4cf2-b7d8-1bb94267e1c9")


class MemoryTextStore:
    """測試專用 ITextStoreACP；只存放測試字串，不觸及使用者文件。"""

    def __init__(self):
        self.refs = 1
        self.sink = None
        self.locked = 0
        self.text = []
        self.start = 0
        self.end = 0
        self.write_count = 0
        self.callbacks = []
        methods = [
            (HR, [c.POINTER(Guid), PPTR], self.query),
            (ULONG, [], self.add_ref),
            (ULONG, [], self.release),
            (HR, [c.POINTER(Guid), PTR, DWORD], self.advise),
            (HR, [PTR], self.unadvise),
            (HR, [DWORD, c.POINTER(HR)], self.request_lock),
            (HR, [c.POINTER(Status)], self.status),
            (HR, [LONG, LONG, ULONG, c.POINTER(LONG), c.POINTER(LONG)], self.query_insert),
            (HR, [ULONG, ULONG, c.POINTER(Selection), c.POINTER(ULONG)], self.get_selection),
            (HR, [ULONG, c.POINTER(Selection)], self.set_selection),
            (HR, [LONG, LONG, PTR, ULONG, c.POINTER(ULONG), c.POINTER(Run), ULONG,
                  c.POINTER(ULONG), c.POINTER(LONG)], self.get_text),
            (HR, [DWORD, LONG, LONG, PTR, ULONG, c.POINTER(Change)], self.set_text),
            (HR, [LONG, LONG, PPTR], self.unimplemented),
            (HR, [LONG, c.POINTER(Guid), c.POINTER(Guid), PPTR], self.unimplemented),
            (HR, [c.POINTER(Guid), PTR, c.POINTER(LONG)], self.unimplemented),
            (HR, [DWORD, LONG, LONG, PTR, c.POINTER(Change)], self.unimplemented),
            (HR, [DWORD, PTR, ULONG, c.POINTER(LONG), c.POINTER(LONG), c.POINTER(Change)], self.insert_text),
            (HR, [DWORD, PTR, c.POINTER(LONG), c.POINTER(LONG), c.POINTER(Change)], self.unimplemented),
            (HR, [DWORD, ULONG, PTR], self.unimplemented),
            (HR, [LONG, ULONG, PTR, DWORD], self.unimplemented),
            (HR, [LONG, ULONG, PTR, DWORD], self.unimplemented),
            (HR, [LONG, LONG, ULONG, PTR, DWORD, c.POINTER(LONG), c.POINTER(LONG), c.POINTER(LONG)], self.unimplemented),
            (HR, [ULONG, PTR, c.POINTER(ULONG)], self.unimplemented),
            (HR, [c.POINTER(LONG)], self.get_end),
            (HR, [c.POINTER(DWORD)], self.get_active_view),
            (HR, [DWORD, PTR, DWORD, c.POINTER(LONG)], self.unimplemented),
            (HR, [DWORD, LONG, LONG, PTR, c.POINTER(LONG)], self.unimplemented),
            (HR, [DWORD, PTR], self.unimplemented),
            (HR, [DWORD, PPTR], self.get_window),
        ]
        for restype, args, function in methods:
            self.callbacks.append(WIN(restype, PTR, *args)(function))
        self.table = (PTR * len(methods))(*[c.cast(fn, PTR).value for fn in self.callbacks])
        self.obj = Obj(c.cast(self.table, c.POINTER(PTR)))
        self.ptr = c.cast(c.pointer(self.obj), PTR)

    def query(self, this, iid, out):
        out[0] = None
        if bytes(iid.contents) not in (bytes(IUNKNOWN), bytes(ITEXTSTOREACP)):
            return E_NOINTERFACE
        out[0] = this
        self.refs += 1
        return S_OK

    def add_ref(self, this):
        self.refs += 1
        return self.refs

    def release(self, this):
        self.refs -= 1
        return self.refs

    def advise(self, this, iid, sink, mask):
        hr, found = query(sink, ITEXTSTOREACPSINK)
        if hr < 0:
            return hr
        if self.sink:
            release(self.sink)
        self.sink = found
        return S_OK

    def unadvise(self, this, sink):
        if self.sink:
            release(self.sink)
            self.sink = None
        return S_OK

    def request_lock(self, this, flags, session):
        if not self.sink or self.locked:
            return E_FAIL
        self.locked = flags
        session[0] = call(self.sink, 8, [DWORD], flags)
        self.locked = 0
        return S_OK

    def status(self, this, result):
        result[0] = Status(0, 0x8 | 0x80)
        return S_OK

    def query_insert(self, this, start, end, count, out_start, out_end):
        out_start[0], out_end[0] = start, end
        return S_OK

    def get_selection(self, this, index, count, result, fetched):
        if count:
            result[0] = Selection(self.start, self.end, 2, 0)
            fetched[0] = 1
        else:
            fetched[0] = 0
        return S_OK

    def set_selection(self, this, count, selections):
        if count != 1:
            return E_FAIL
        self.start, self.end = selections[0].start, selections[0].end
        return S_OK

    def get_text(self, this, start, end, buffer, capacity, written, runs, run_capacity, run_count, next_pos):
        end = len(self.text) if end < 0 else min(end, len(self.text))
        chunk = self.text[start:end][:capacity] if buffer else []
        if buffer:
            data = c.cast(buffer, c.POINTER(c.c_uint16))
            for index, item in enumerate(chunk):
                data[index] = item
        if written:
            written[0] = len(chunk)
        if run_count:
            run_count[0] = 1 if runs and run_capacity and chunk else 0
        if runs and run_capacity and chunk:
            runs[0] = Run(len(chunk), 0)
        if next_pos:
            next_pos[0] = start + len(chunk)
        return S_OK

    def replace(self, start, end, text, count, change):
        chars = list(c.cast(text, c.POINTER(c.c_uint16))[:count]) if count else []
        self.text[start:end] = chars
        self.start = self.end = start + len(chars)
        self.write_count += 1
        if change:
            change[0] = Change(start, end, start + len(chars))

    def set_text(self, this, flags, start, end, text, count, change):
        self.replace(start, end, text, count, change)
        return S_OK

    def insert_text(self, this, flags, text, count, start_out, end_out, change):
        start, end = self.start, self.end
        if start_out:
            start_out[0] = start
        if end_out:
            end_out[0] = start + count
        if not flags & 0x2:
            self.replace(start, end, text, count, change)
        return S_OK

    def get_end(self, this, out):
        out[0] = len(self.text)
        return S_OK

    def get_active_view(self, this, out):
        out[0] = 1
        return S_OK

    def get_window(self, this, view, out):
        out[0] = None
        return S_OK

    def unimplemented(self, *args):
        return E_NOTIMPL

    def content(self):
        return bytes((c.c_uint16 * len(self.text))(*self.text)).decode("utf-16-le")


class FactoryProxy:
    """攔截測試程序內的類別工廠，取得 TSF 啟用的正式服務物件。"""

    def __init__(self, real):
        self.real = real
        self.refs = 1
        self.processor = None
        methods = [
            (HR, [c.POINTER(Guid), PPTR], self.query),
            (ULONG, [], self.add_ref),
            (ULONG, [], self.release),
            (HR, [PTR, c.POINTER(Guid), PPTR], self.create),
            (HR, [LONG], self.lock),
        ]
        self.callbacks = [WIN(restype, PTR, *args)(fn) for restype, args, fn in methods]
        self.table = (PTR * len(methods))(*[c.cast(fn, PTR).value for fn in self.callbacks])
        self.obj = Obj(c.cast(self.table, c.POINTER(PTR)))
        self.ptr = c.cast(c.pointer(self.obj), PTR)

    def query(self, this, iid, out):
        out[0] = None
        if bytes(iid.contents) not in (bytes(IUNKNOWN), bytes(ICLASSFACTORY)):
            return E_NOINTERFACE
        out[0] = this
        self.refs += 1
        return S_OK

    def add_ref(self, this):
        self.refs += 1
        return self.refs

    def release(self, this):
        self.refs -= 1
        return self.refs

    def create(self, this, outer, iid, out):
        hr = call(self.real, 3, [PTR, c.POINTER(Guid), PPTR], outer, iid, out)
        if hr >= 0 and out[0]:
            qi_hr, processor = query(out[0], ITEXTINPUTPROCESSOR)
            if qi_hr >= 0:
                if self.processor:
                    release(self.processor)
                self.processor = processor
        return hr

    def lock(self, this, lock):
        return call(self.real, 4, [LONG], lock)


def create_com(ole, class_text, interface_text):
    clsid, iid = guid(class_text), guid(interface_text)
    out = PTR()
    checked("CoCreateInstance", ole.CoCreateInstance(c.byref(clsid), None, 1, c.byref(iid), c.byref(out)))
    return out


def main():
    ole = c.WinDLL("ole32")
    ole.CoInitializeEx.argtypes = [PTR, DWORD]
    ole.CoInitializeEx.restype = HR
    ole.CoCreateInstance.argtypes = [c.POINTER(Guid), PTR, DWORD, c.POINTER(Guid), PPTR]
    ole.CoCreateInstance.restype = HR
    ole.CoRegisterClassObject.argtypes = [c.POINTER(Guid), PTR, DWORD, DWORD, c.POINTER(DWORD)]
    ole.CoRegisterClassObject.restype = HR
    checked("CoInitializeEx", ole.CoInitializeEx(None, 2))
    dll_path = Path("outputs/rust_ime_current.dll").resolve()
    dll = c.WinDLL(str(dll_path))
    dll.DllGetClassObject.argtypes = [c.POINTER(Guid), c.POINTER(Guid), PPTR]
    dll.DllGetClassObject.restype = HR
    factory = PTR()
    checked("Release DllGetClassObject", dll.DllGetClassObject(c.byref(OUR_CLSID), c.byref(ICLASSFACTORY), c.byref(factory)))
    proxy = FactoryProxy(factory)
    registration = DWORD()
    checked("CoRegisterClassObject", ole.CoRegisterClassObject(c.byref(OUR_CLSID), proxy.ptr, 1, 1, c.byref(registration)))

    manager = create_com(ole, "529a9e6b-6587-4f23-ab9e-9c7d683e3c50", "aa80e801-2021-11d2-93e0-0060b067b86e")
    profiles = create_com(ole, "33c53a50-f456-4884-b049-85fd643ecfed", "71c6e74c-0f28-11d8-a82a-00065b84435c")
    client = DWORD()
    checked("ThreadMgr.Activate", call(manager, 3, [c.POINTER(DWORD)], c.byref(client)))
    document = PTR()
    checked("CreateDocumentMgr", call(manager, 5, [PPTR], c.byref(document)))
    store = MemoryTextStore()
    context = PTR()
    cookie = DWORD()
    checked("CreateContext", call(document, 3, [DWORD, DWORD, PTR, PPTR, c.POINTER(DWORD)], client.value, 0, store.ptr, c.byref(context), c.byref(cookie)))
    checked("Push", call(document, 4, [PTR], context))
    checked("SetFocus", call(manager, 8, [PTR], document))
    checked("ActivateProfile(for process)", call(profiles, 3, [DWORD, c.c_uint16, c.POINTER(Guid), c.POINTER(Guid), PTR, DWORD], 1, 0x0404, c.byref(OUR_CLSID), c.byref(PROFILE), None, 0x10000004))
    if not proxy.processor:
        raise RuntimeError("TSF 未建立正式版文字服務物件")
    hr, sink = query(proxy.processor, IKEYEVENTSINK)
    checked("Query key sink", hr)
    expected = "測試：倉頡三代"
    for index in range(2):
        eaten = LONG()
        checked("OnTestKeyDown", call(sink, 4, [PTR, c.c_size_t, c.c_ssize_t, c.POINTER(LONG)], context, 0x78, 0, c.byref(eaten)))
        if eaten.value != 1:
            raise RuntimeError("F9 未被服務辨識")
        checked("OnKeyDown", call(sink, 6, [PTR, c.c_size_t, c.c_ssize_t, c.POINTER(LONG)], context, 0x78, 0, c.byref(eaten)))
        print(f"F9 {index + 1}: eaten={eaten.value}; text={store.content()!r}; writes={store.write_count}", flush=True)
        if eaten.value != 1 or store.content() != expected * (index + 1) or store.write_count != index + 1:
            raise RuntimeError("實際文字儲存結果與預期不符")
        checked("OnKeyUp", call(sink, 7, [PTR, c.c_size_t, c.c_ssize_t, c.POINTER(LONG)], context, 0x78, 0, c.byref(eaten)))

    release(sink)
    checked("SetFocus(NULL)", call(manager, 8, [PTR], None))
    checked("Pop", call(document, 5, [DWORD], 1))
    release(context)
    release(document)
    checked("ThreadMgr.Deactivate", call(manager, 4, []))
    release(proxy.processor)
    release(manager)
    release(profiles)
    checked("CoRevokeClassObject", ole.CoRevokeClassObject(registration.value))
    release(factory)
    ole.CoUninitialize()
    print("PASS: 正式 DLL 經由 Windows TSF 一次提交完整文字，連續兩次成功。", flush=True)


if __name__ == "__main__":
    main()
