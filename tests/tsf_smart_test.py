"""在隔離字庫、真正的 Windows TSF 與可選 AppContainer 驗證智能組句。"""

import argparse
from contextlib import contextmanager
import ctypes as c
import json
import math
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import uuid
import winreg
import xml.etree.ElementTree as ET

sys.dont_write_bytecode = True
import appcontainer_test as sandbox
import tsf_real_store_test as t


ROOT = Path(__file__).resolve().parent.parent
CANDIDATE_LIST = t.guid("ea1ea138-19df-11d7-a6d2-00065b84435c")
CANDIDATE_BEHAVIOR = t.guid("85fad185-58ce-497a-9460-355366b64b9a")
UI_MANAGER = t.guid("ea1ea135-19df-11d7-a6d2-00065b84435c")
UI_SINK = t.guid("ea1ea136-19df-11d7-a6d2-00065b84435c")
COM_SOURCE = t.guid("4ea48a35-60ae-446f-8fd6-e6a8d82459f7")
DOCUMENT_EVENTS = t.guid("aa80e80e-2021-11d2-93e0-0060b067b86e")
ESC, ENTER, SPACE, BACKSPACE, LEFT, RIGHT, F4, APOSTROPHE = 0x1B, 13, 32, 8, 0x25, 0x27, 0x73, 0xDE
UP, DOWN = 0x26, 0x28
PRIVATE_TEXT = "智能組句隔離測試私人長詞條應當完整提交\n測試尾行"
SMART_CASES = (
    ("ofvd", "你好"), ("a'b", "日月"), ("sikfaan", "食飯"),
    ("ghfc", "恭喜發財"), ("gungheifc", "恭喜發財"), ("neixxhoux", "你好"),
)


def check(label, hr):
    if hr < 0:
        raise RuntimeError(f"{label}：{t.hr_text(hr)}")


def interface(obj, iid):
    hr, result = t.query(obj, iid)
    check("QueryInterface", hr)
    return result


class TrackingUiSink(t.UiElementSink):
    def __init__(self):
        super().__init__()
        self.active = {}
        self.updated_at = 0

    def begin(self, this, element_id, show):
        self.active[element_id] = None
        return super().begin(this, element_id, show)

    def end(self, this, element_id):
        self.active.pop(element_id, None)
        return super().end(this, element_id)

    def update(self, this, element_id):
        self.updated_at = time.perf_counter_ns()
        return super().update(this, element_id)


class TsfHost:
    def __init__(self, dll, *, appcontainer=False):
        self.ole = ole = t.load_ole32()
        ole.CoRevokeClassObject.argtypes = [t.DWORD]
        check("CoInitializeEx", ole.CoInitializeEx(None, 2))
        self.dll = c.WinDLL(str(dll))
        self.dll.DllGetClassObject.argtypes = [c.POINTER(t.Guid), c.POINTER(t.Guid), t.PPTR]
        self.dll.DllGetClassObject.restype = t.HR
        self.factory, self.registration = t.PTR(), t.DWORD()
        check("DllGetClassObject", self.dll.DllGetClassObject(c.byref(t.OUR_CLSID), c.byref(t.ICLASSFACTORY), c.byref(self.factory)))
        self.proxy = t.FactoryProxy(self.factory)
        check("CoRegisterClassObject", ole.CoRegisterClassObject(t.OUR_CLSID, self.proxy.ptr, 1, 1, c.byref(self.registration)))

        create = t.create_com
        self.manager = manager = create(ole, "529a9e6b-6587-4f23-ab9e-9c7d683e3c50", "3e90ade3-7594-4cb0-bb58-69628f5f458c")
        self.profiles = create(ole, "33c53a50-f456-4884-b049-85fd643ecfed", "71c6e74c-0f28-11d8-a82a-00065b84435c")
        # 沙盒先選定程序內嘅設定檔，桌面仍測試有焦點後切換輸入法。
        if appcontainer:
            t.activate_oxide_profile(self.profiles)
        client = t.DWORD()
        check("ActivateEx", t.call(manager, 14, [c.POINTER(t.DWORD), t.DWORD], c.byref(client), 4))
        self.ui_manager = interface(manager, UI_MANAGER)
        self.ui_source = interface(self.ui_manager, COM_SOURCE)
        self.ui_sink = TrackingUiSink()
        self.ui_cookie = t.DWORD()
        check("Advise UIElement sink", t.call(self.ui_source, 3, [c.POINTER(t.Guid), t.PTR, c.POINTER(t.DWORD)], UI_SINK, self.ui_sink.ptr, c.byref(self.ui_cookie)))
        self.document, self.context = t.PTR(), t.PTR()
        self.store = t.MemoryTextStore()
        check("CreateDocumentMgr", t.call(manager, 5, [t.PPTR], c.byref(self.document)))
        cookie = t.DWORD()
        check("CreateContext", t.call(self.document, 3, [t.DWORD, t.DWORD, t.PTR, t.PPTR, c.POINTER(t.DWORD)],
                                     client.value, 0, self.store.ptr, c.byref(self.context), c.byref(cookie)))
        check("Push context", t.call(self.document, 4, [t.PTR], self.context))
        check("Focus", t.call(manager, 8, [t.PTR], self.document))
        if not appcontainer:
            t.activate_oxide_profile(self.profiles)
        assert self.proxy.processor, "未啟用程序內的測試 DLL"
        self.key_sink = interface(self.proxy.processor, t.IKEYEVENTSINK)
        self.oleauto = c.WinDLL("oleaut32")
        self.oleauto.SysStringLen.argtypes = [t.PTR]
        self.oleauto.SysStringLen.restype = t.ULONG
        self.oleauto.SysFreeString.argtypes = [t.PTR]
        self.foreground_window = c.WinDLL("user32").GetForegroundWindow
        self.foreground_window.restype = t.PTR

    def close(self):
        t.release(self.key_sink)
        check("Clear focus", t.call(self.manager, 8, [t.PTR], None))
        check("Pop", t.call(self.document, 5, [t.DWORD], 1))
        t.release(self.context)
        t.release(self.document)
        check("Unadvise UIElement sink", t.call(self.ui_source, 4, [t.DWORD], self.ui_cookie.value))
        t.release(self.ui_source)
        t.release(self.ui_manager)
        check("Deactivate", t.call(self.manager, 4, []))
        t.release(self.proxy.processor)
        t.release(self.manager)
        t.release(self.profiles)
        check("CoRevokeClassObject", self.ole.CoRevokeClassObject(self.registration.value))
        t.release(self.factory)
        self.ole.CoUninitialize()

    def event(self, method, key, flags=0):
        eaten = t.LONG()
        check(f"按鍵 {key:#x} 回呼 {method}", t.call(self.key_sink, method,
              [t.PTR, c.c_size_t, c.c_ssize_t, c.POINTER(t.LONG)], self.context, key, flags, c.byref(eaten)))
        return eaten.value

    def press(self, key, flags=0):
        foreground = self.foreground_window()
        locks = self.store.lock_id
        writes = self.store.write_count
        assert self.event(4, key, flags) == 1, f"按鍵 {key:#x} 未通過 TSF 預判"
        assert self.event(6, key, flags) == 1, (
            f"按鍵 {key:#x} 未被 TSF 處理，前景 {foreground!r} → {self.foreground_window()!r}，"
            f"文字鎖 {locks} → {self.store.lock_id}，寫入 {writes} → {self.store.write_count}"
        )
        release_flags = flags | 0xC0000000 if flags else 0
        if self.event(5, key, release_flags):
            self.event(7, key, release_flags)

    def type_keys(self, code):
        for index, key in enumerate(code, 1):
            try:
                self.press(APOSTROPHE if key == "'" else ord(key.upper()))
            except AssertionError as error:
                raise AssertionError(f"{error}，第 {index}／{len(code)} 鍵，測試程序 PID {os.getpid()}") from error

    def arrow(self, key, count=1, handled=True, *, control=False):
        user32 = c.WinDLL("user32", use_last_error=True)
        keys = c.c_ubyte * 256
        user32.GetKeyboardState.argtypes = [c.POINTER(c.c_ubyte)]
        user32.SetKeyboardState.argtypes = [c.POINTER(c.c_ubyte)]
        saved = keys()
        if not user32.GetKeyboardState(saved):
            raise c.WinError(c.get_last_error())
        modifiers = keys.from_buffer_copy(saved)
        modifiers[0x11] = 0x80 if control else 0
        if not user32.SetKeyboardState(modifiers):
            raise c.WinError(c.get_last_error())
        try:
            flags = 0x01000001 | ({LEFT: 0x4B, RIGHT: 0x4D, UP: 0x48, DOWN: 0x50}[key] << 16)
            for _ in range(count):
                assert self.event(4, key, flags) == 1, "方向鍵未通過 TSF 預判"
                assert bool(self.event(6, key, flags)) == handled, "方向鍵處理結果有誤"
                flags |= 0x40000000
            assert bool(self.event(5, key, flags | 0x80000000)) == handled
            assert bool(self.event(7, key, flags | 0x80000000)) == handled
        finally:
            user32.SetKeyboardState(saved)

    @contextmanager
    def ui(self, iid):
        for element_id in reversed(self.ui_sink.active):
            element = t.PTR()
            check("GetUIElement", t.call(self.ui_manager, 6, [t.DWORD, t.PPTR], element_id, c.byref(element)))
            try:
                hr, candidates = t.query(element, iid)
            finally:
                t.release(element)
            if hr != t.E_NOINTERFACE:
                check("QueryInterface", hr)
                try:
                    yield candidates
                finally:
                    t.release(candidates)
                return
        yield None

    def previews(self, maximum=9):
        with self.ui(CANDIDATE_LIST) as candidates:
            if not candidates:
                return []
            count = t.DWORD()
            check("GetCount", t.call(candidates, 9, [c.POINTER(t.DWORD)], c.byref(count)))
            result = []
            for index in range(min(count.value, maximum)):
                value = t.PTR()
                check("GetString", t.call(candidates, 11, [t.DWORD, t.PPTR], index, c.byref(value)))
                try:
                    result.append(c.wstring_at(value, self.oleauto.SysStringLen(value)))
                finally:
                    self.oleauto.SysFreeString(value)
            return result

    def assert_commit(self, before, text, write_start):
        assert self.store.content() == before + text, f"預期上屏 {text!r}，收到 {self.store.content()[len(before):]!r}"
        assert self.store.wrote_payload_once(write_start, text), f"上屏作業未一次提交 {text!r}"
        assert not self.previews(), "上屏後候選 UIElement 仍在顯示"

    def commit(self, before, text, key):
        write_start = self.store.write_count
        self.press(key)
        self.assert_commit(before, text, write_start)

    def choose(self, text):
        items = self.previews()
        assert text in items, f"首九項缺少 {text!r}：{items!r}"
        self.press(ord("1") + items.index(text))

    def select(self, index):
        with self.ui(CANDIDATE_BEHAVIOR) as candidates:
            assert candidates
            check("SetSelection", t.call(candidates, 15, [t.DWORD], index))

    def check_code(self, code, text):
        before = self.store.content()
        self.type_keys(code)
        items = self.previews()
        assert text in items, f"{code!r} 首九項缺少 {text!r}：{items!r}，組字內容 {self.store.content()!r}"
        self.commit(before, text, ord("1") + items.index(text))

    def menu(self, scheme, state, candidate_prediction=None):
        self.press(F4)
        entries = self.previews(10)
        assert len(entries) == (9 if scheme in ("速成", "粵拼") else 8), entries
        assert entries[6] == f"輸入方案　{scheme}", entries
        label = "候選預測" if scheme == "筆劃" else "智能組句"
        assert entries[7] == f"{label}　{state}", entries
        if candidate_prediction is not None:
            assert entries[8] == f"候選預測　{candidate_prediction}", entries


def exercise(dll, asset_mode, sample_count, appcontainer, peer):
    if appcontainer:
        assert_appcontainer(dll.parent.parent)
    host = TsfHost(dll, appcontainer=appcontainer)
    try:
        if peer:
            host.menu("粵拼", "關", "關")
            host.press(ESC)
            host.check_code("sik", "食")
            for scheme, state in (("倉頡", "開"), ("速成", "關"), ("筆劃", "關")):
                host.press(F4)
                host.press(ord("7"))
                host.press(F4)
                host.menu(scheme, state, "開" if scheme in ("速成", "粵拼") else None)
                host.press(ESC)
        else:
            check_inputs(host, asset_mode, sample_count, appcontainer)
    finally:
        host.close()
    if peer:
        print("PASS　Broker 重啟後，第二個 TSF 宿主繼承四種方案與速成候選預測的獨立設定。", flush=True)
    else:
        print(f"PASS　Windows TSF {struct.calcsize('P') * 8} 位元，{asset_mode}，"
              f"{'AppContainer' if appcontainer else '桌面 UIElement'}", flush=True)


def check_inputs(host, asset_mode, sample_count, appcontainer):
    host.menu("倉頡", "關")
    host.press(ESC)
    host.check_code("onf", "你")
    check_raw_miss(host, "qqqqqqq")
    host.menu("倉頡", "關")
    host.press(ord("8"))
    host.press(F4)
    check_pending_separator(host, "onf")
    if asset_mode != "no-words":
        check_displayed_split(host, "onfa", "你日", "人弓火'日")
        check_displayed_split(host, "onfvnd", "你好", "人弓火'女弓木")
    host.menu("倉頡", "開")
    host.press(ord("7"))  # 倉頡 → 速成
    host.press(F4)
    host.menu("速成", "開", "開")
    host.press(ESC)
    host.check_code("of", "你")
    check_pending_separator(host, "of")
    before = host.store.content()
    host.type_keys("ab")
    short_quick = host.previews()
    assert short_quick and short_quick[0], "速成兩鍵候選為空"
    host.press(ESC)
    assert host.store.content() == before

    if asset_mode == "no-words":
        host.type_keys("ofvd")
        assert "你好" not in host.previews(), "詞表移除後仍顯示智能組句"
        host.commit(before, "ofvd", ENTER)
    else:
        check_displayed_split(host, "ofvd", "你好", "人火'女木")
        check_displayed_split(host, "of'vd", "你好", "人火'女木")
        for code, text in SMART_CASES[:2]:
            host.check_code(code, text)
        host.type_keys("ofv")
        assert "你好" in host.previews(27), "速成未提供最後一段的補全候選"
        host.press(ESC)
        check_quick_edits(host)
        check_latency(host, sample_count, (("of", "你"), ("ofvd", "你好")))
        if asset_mode == "all-assets":
            for key in "qgh":
                host.type_keys(key)
                assert host.previews() and host.previews()[0] != "「已達上限」", host.previews()
            host.press(ESC)
            # 移除計數上限後，超過 72 鍵的可解碼輸入仍會回傳整句。
            host.type_keys("ofvd" * 19)
            assert "你好" * 19 in host.previews(), host.previews()
            host.press(ESC)

    before = host.store.content()
    host.type_keys("ofvd")
    host.menu("速成", "開")
    host.press(ord("8"))
    assert host.previews()[7] == "智能組句　關"
    host.press(F4)
    disabled = host.previews()
    assert "智能組句　關" not in disabled, "關閉智能組句後 F4 無法關閉選單"
    assert "你好" not in disabled, "關閉後仍有整句候選"
    host.menu("速成", "關")
    host.press(ord("8"))
    host.press(F4)
    if asset_mode != "no-words":
        assert "你好" in host.previews(), "重開後未按目前碼重算整句候選"
    host.commit(before, "ofvd", ENTER)
    check_private(host)

    # 已輸入的分隔符在關閉智能組句後仍可隨原碼提交。
    before = host.store.content()
    host.type_keys("a'b")
    host.menu("速成", "開")
    host.press(ord("8"))
    host.press(F4)
    disabled = host.previews()
    assert "智能組句　關" not in disabled and "日月" not in disabled
    host.commit(before, "a'b", ENTER)

    # 比對原有速成兩鍵候選順序，並驗證其他方案各自保存設定。
    check_raw_miss(host, "qqqq")
    host.type_keys("ab")
    assert host.previews() == short_quick
    host.press(ESC)
    check_quick_prediction(host, asset_mode)
    host.menu("速成", "關")
    host.press(ord("7"))  # 速成 → 筆劃
    host.press(F4)
    host.menu("筆劃", "開")
    host.press(ESC)
    before = host.store.content()
    for key in (0x68, 0x65, 0x67, 0x67):
        host.press(key)
    host.commit(before, "日", ord("1"))
    # 小鍵盤 Enter 帶延伸鍵旗標；確認目前選中嘅候選，主鍵盤 Enter 照常上屏原碼。
    before = host.store.content()
    host.press(0x67)
    candidates = host.previews()
    assert len(candidates) >= 2, candidates
    host.press(DOWN)
    write_start = host.store.write_count
    host.press(ENTER, 0x011C0001)
    host.assert_commit(before, candidates[1], write_start)
    before = host.store.content()
    host.type_keys("u")
    write_start = host.store.write_count
    host.press(ENTER, 0x001C0001)
    host.assert_commit(before, "u", write_start)
    assert host.event(4, ENTER, 0x011C0001) == 0, "無組字時不應攔截小鍵盤 Enter"
    assert host.event(4, ENTER, 0x001C0001) == 0, "無組字時不應攔截主鍵盤 Enter"
    check_stroke_prediction(host, asset_mode)
    host.menu("筆劃", "開")
    host.press(ord("8"))  # 保留關閉狀態供重啟後驗證。
    host.press(ord("7"))  # 筆劃 → 粵拼
    host.press(F4)
    host.menu("粵拼", "開")
    host.press(ESC)
    host.check_code("sik", "食")
    check_pending_separator(host, "sik")
    if asset_mode != "no-words":
        check_displayed_split(host, "sikfaan", "食飯", "sik'faan")
        check_displayed_split(host, "neixx'houx", "你好", "neixx'houx")
        for code, text in SMART_CASES[2:]:
            host.check_code(code, text)
        for code, text in (("nganvv'hongvv", "銀行"), ("anvv'hongvv", "銀行"),
                           ("haangvv'louqq", "行路")):
            host.check_code(code, text)
        check_jyutping_edits(host, asset_mode)
        check_boundary_and_page_keys(host, asset_mode)
        before = host.store.content()
        host.type_keys("neiqhoux")
        assert "你好" not in host.previews(), "明示錯調仍出現你好"
        host.press(ESC)
        assert host.store.content() == before
        check_latency(host, sample_count, SMART_CASES[2:])
        if asset_mode == "all-assets":
            check_search_limit(host, "ghfc" * 30)
    if not appcontainer:
        check_separator_during_reload(host)
    host.menu("粵拼", "開", "開")
    host.press(ord("9"))
    host.press(ord("8"))
    host.press(F4)


def check_raw_miss(host, code):
    before = host.store.content()
    host.type_keys(code)
    assert not host.previews(), f"無候選的長碼 {code!r} 仍有候選框"
    assert host.store.content() == before + code, host.store.content()
    host.press(ESC)
    assert host.store.content() == before


def check_search_limit(host, code):
    before = host.store.content()
    host.type_keys(code)
    assert host.previews() == ["「已達上限」"], host.previews()
    host.press(ord("1"))
    assert host.previews() == ["「已達上限」"], "超限提示可被選取"
    host.commit(before, code, ENTER)
    host.check_code("sik", "食")


def check_stroke_prediction(host, asset_mode):
    code = "ukuuk"
    host.menu("筆劃", "開")
    host.press(ord("8"))
    host.press(F4)
    host.type_keys(code)
    baseline = host.previews()
    assert "擬" in baseline, baseline
    host.press(ESC)
    host.menu("筆劃", "關")
    host.press(ord("8"))
    host.press(F4)
    host.type_keys(code)
    assert host.previews() == baseline, "沒有前文卻重排了筆劃候選"
    host.press(ESC)
    model = asset_mode == "all-assets"
    for interrupt in (None, SPACE, LEFT, "focus"):
        host.check_code("uiojiuuiikuuuoj", "模")
        if interrupt == "focus":
            events = interface(host.proxy.processor, DOCUMENT_EVENTS)
            try:
                # 模擬宿主的文件焦點通知，沿用其他 UI-less TSF 測試的方式。
                check("離開測試輸入框", t.call(events, 5, [t.PTR, t.PTR], None, host.document))
                check("返回測試輸入框", t.call(events, 5, [t.PTR, t.PTR], host.document, None))
            finally:
                t.release(events)
        elif interrupt is not None:
            if host.event(4, interrupt):
                host.press(interrupt)
        host.type_keys(code)
        candidates = host.previews()
        if model and interrupt is None:
            assert candidates.index("擬") < baseline.index("擬"), (baseline, candidates)
            print(f"PASS　上屏「模」後，「擬」由第 {baseline.index('擬') + 1} 位升至第 {candidates.index('擬') + 1} 位。", flush=True)
        else:
            assert candidates == baseline, (baseline, candidates, interrupt)
        host.press(ESC)

    before = host.store.content()
    host.type_keys("uiojiuuiikuuuoj")
    composing = host.store.content()
    host.store.defer_write_once = True
    host.choose("模")
    host.type_keys(code)
    assert host.store.content() == composing, "編輯鎖獲准前已改寫文件"
    host.store.grant_deferred_write()
    host.press(UP)
    candidates = host.previews()
    if model:
        assert candidates.index("擬") < baseline.index("擬"), (baseline, candidates)
    else:
        assert candidates == baseline, (baseline, candidates)
    host.press(ESC)
    assert host.store.content() == before + "模", host.store.content()


def check_quick_prediction(host, asset_mode):
    def choices(after_context=False, native_space=False):
        if after_context:
            host.check_code("dk", "模")
        if native_space:
            assert host.event(4, SPACE) == 0
        host.type_keys("qo")
        candidates = host.previews()
        host.press(ESC)
        return candidates

    host.menu("速成", "關", "開")
    host.press(ord("9"))
    host.press(F4)
    baseline = choices(after_context=True)
    assert "擬" in baseline, baseline
    host.menu("速成", "關", "關")
    host.press(ord("9"))
    host.press(F4)
    assert choices() == baseline
    predicted = choices(after_context=True)
    if asset_mode == "all-assets":
        assert predicted.index("擬") < baseline.index("擬"), (baseline, predicted)
        print(f"PASS　速成 qo 在「模」後將「擬」由第 {baseline.index('擬') + 1} 位"
              f"推到第 {predicted.index('擬') + 1} 位。", flush=True)
    else:
        assert predicted == baseline
    assert choices(after_context=True, native_space=True) == baseline

    before = host.store.content()
    host.type_keys("dk")
    preedit = host.store.content()
    host.store.defer_write_once = True
    host.choose("模")
    host.type_keys("qo")
    assert host.store.content() == preedit
    host.store.grant_deferred_write()
    host.press(UP)
    assert host.previews() == predicted, (predicted, host.previews())
    host.press(ESC)
    assert host.store.content() == before + "模"


def check_pending_separator(host, code):
    before = host.store.content()
    host.type_keys(code)
    composing = host.store.content()
    candidates = host.previews()
    assert candidates
    host.press(APOSTROPHE)
    assert host.store.content() == composing + "'"
    assert host.previews() == candidates
    host.press(BACKSPACE)
    assert host.store.content() == composing
    host.press(ESC)
    assert host.store.content() == before


def check_displayed_split(host, code, text, preedit):
    before = host.store.content()
    host.type_keys(code)
    items = host.previews(27)
    assert text in items, f"{code!r} 缺少 {text!r}，收到 {items!r}"
    host.select(items.index(text))
    assert host.store.content() == before + preedit, host.store.content()[len(before):]
    host.commit(before, text, SPACE)


def check_separator_during_reload(host):
    fixture = Path(host.dll._name).resolve().parent.parent
    assert fixture.parent == (ROOT / "work/smart-tsf").resolve()
    dictionary = fixture / "data/dictionaries/custom.dict.yaml"
    original = dictionary.read_text(encoding="utf-8")
    before = host.store.content()
    host.type_keys("sik")
    candidates = host.previews()
    assert len(candidates) >= 2
    host.select(1)
    try:
        extra = "熱載詞"
        dictionary.write_text(original + f"{extra}\tsik\n", encoding="utf-8")
        host.press(APOSTROPHE)
        assert host.previews() == candidates, "單引號之前的候選被熱重載替換"
        host.commit(before, candidates[1], SPACE)
        host.type_keys("sik")
        updated = host.previews(256)
        assert extra in updated, f"下次組字未載入修改後的詞庫，共有 {len(updated)} 項"
        host.press(ESC)
    finally:
        dictionary.write_text(original, encoding="utf-8")


def check_private(host):
    before = host.store.content()
    host.type_keys("mynote")
    preview = host.previews()[0]
    assert preview == PRIVATE_TEXT[:20].replace("\n", "↵") + "...", f"速成私人詞條縮略文字有誤：{preview!r}"
    host.commit(before, PRIVATE_TEXT, ord("1"))


def check_quick_edits(host):
    before = host.store.content()
    host.type_keys("ofvd")
    host.arrow(LEFT, count=2)
    assert_preedit(host, before, "人火女木", len("人火"))
    items = host.previews()
    assert "你" in items, items
    with host.ui(CANDIDATE_BEHAVIOR) as candidates:
        assert candidates
        check("SetSelection", t.call(candidates, 15, [t.DWORD], items.index("你")))
        check("Finalize", t.call(candidates, 16, []))
    assert_preedit(host, before, "你女木", len("你女木"))
    assert host.previews()[0].startswith("你"), host.previews()
    host.commit(before, "你好", ord("1") + host.previews().index("你好"))

    before = host.store.content()
    host.type_keys("ofvd")
    host.arrow(LEFT)
    host.store.reject_selection_once = True
    host.arrow(LEFT)
    assert not host.store.reject_selection_once
    assert_preedit(host, before, "人火女木", len("人火"))
    host.press(ESC)
    assert host.store.content() == before


def assert_preedit(host, before, text, caret):
    prefix = before + text[:caret]
    offset = len(prefix.encode("utf-16-le")) // 2
    assert host.store.content() == before + text, host.store.content()[len(before):]
    assert (host.store.start, host.store.end) == (offset, offset), (
        "原生 TSF 游標位置", offset, host.store.start, host.store.end
    )


def check_jyutping_edits(host, asset_mode):
    before = host.store.content()
    host.type_keys("nei'houx")
    writes = host.store.write_count
    host.store.reject_selection_once = True
    host.arrow(LEFT, handled=False)
    assert_preedit(host, before, "nei'houx", len("nei'houx"))
    assert not host.store.reject_selection_once
    host.arrow(LEFT)
    assert_preedit(host, before, "nei'houx", len("nei'hou"))
    assert host.store.write_count == writes, "只移動游標時重寫咗預編輯"
    host.press(ESC)
    assert host.store.content() == before

    # 詞庫更新可以令 ho 嘅首選拆成 h'o，額外分隔符唔屬於原碼。
    host.type_keys("nei'hou")
    host.arrow(LEFT)
    split = "nei'h'ou" if len(host.previews()[0]) == 3 else "nei'hou"
    assert_preedit(host, before, split, len(split) - 1)
    host.select(host.previews(27).index("你可"))
    host.press(SPACE)
    assert_preedit(host, before, "你可u", len("你可u"))
    assert all(candidate.startswith("你可") for candidate in host.previews())

    host.arrow(LEFT)
    assert_preedit(host, before, "你可u", len("你可"))
    assert not host.previews()
    host.arrow(LEFT)
    assert_preedit(host, before, split, len(split) - 1)
    host.press(BACKSPACE)
    assert_preedit(host, before, "nei'hu", len("nei'h"))
    host.type_keys("o")
    assert_preedit(host, before, split, len(split) - 1)
    host.choose("你可")
    host.press(BACKSPACE)
    assert_preedit(host, before, "你可", len("你可"))
    assert host.previews() == ["你可"]
    host.commit(before, "你可", SPACE)
    if asset_mode == "all-assets":
        host.type_keys("ji")
        assert host.previews()[0] == "以", host.previews()
        host.press(ESC)

    before = host.store.content()
    host.type_keys("nei'hou")
    host.arrow(LEFT)
    host.choose("你可")
    host.press(BACKSPACE)
    host.press(BACKSPACE)
    assert_preedit(host, before, "nei'h", len("nei'h"))
    host.press(ESC)
    assert host.store.content() == before

    host.type_keys("nei'hou")
    host.arrow(LEFT)
    host.choose("你可")
    host.press(ESC)
    assert host.store.content() == before and not host.previews()

    host.type_keys("nei'hou'r")
    assert host.previews() == ["你好　「輸入錯誤」"], host.previews()
    host.commit(before, "你好", SPACE)

    before = host.store.content()
    host.type_keys("ji")
    original = host.previews(27).index("以")
    host.press(ESC)
    host.type_keys("nei'hoji")
    host.arrow(LEFT, count=2)
    host.choose("你可")
    assert_preedit(host, before, "你可ji", len("你可ji"))
    adjusted = host.previews(27).index("你可以")
    assert adjusted <= original and adjusted == 0, (original, adjusted)
    host.press(ESC)
    assert host.store.content() == before
    print(f"PASS　逐碼游標、分段揀字同錯尾保留。加前文前後，以嘅順位係 {original + 1} → {adjusted + 1}。", flush=True)


def check_boundary_and_page_keys(host, asset_mode):
    before = host.store.content()
    host.type_keys("dnlm")
    items = host.previews()
    if asset_mode == "all-assets":
        assert items[0] == "屌你老母", items
    else:
        # 缺少有效模型時只按詞頻同碼匹配打分。五個完整詞條同為零頻。
        assert set(items[:5]) == {"屌你滷味", "屌你老味", "屌你老尾", "屌你鹵味", "屌你老母"}, items
    host.press(ESC)
    assert host.store.content() == before
    code = "nei'hou'ngo'dei'jau'sik'faan"
    points = [index + 1 for index, char in enumerate(code) if char == "'"]
    host.type_keys(code)
    host.arrow(LEFT, control=True)
    assert_preedit(host, before, code, points[-1])
    host.arrow(LEFT, control=True, count=len(points))
    assert_preedit(host, before, code, 0)
    titles = []
    for point in [*points, len(code)]:
        host.arrow(RIGHT, control=True)
        assert_preedit(host, before, code, point)
        candidates = host.previews()
        assert candidates, (point, code)
        titles.append(candidates[0])
    assert all(a != b for a, b in zip(titles, titles[1:])), titles
    host.press(ESC)
    assert host.store.content() == before

    host.type_keys("a")
    with host.ui(CANDIDATE_LIST) as candidates:
        selection = t.DWORD()
        host.arrow(DOWN, control=True)
        check("GetSelection", t.call(candidates, 10, [c.POINTER(t.DWORD)], c.byref(selection)))
        assert selection.value == 9, selection.value
        host.arrow(UP)
        check("GetSelection", t.call(candidates, 10, [c.POINTER(t.DWORD)], c.byref(selection)))
        assert selection.value == 8, selection.value
        host.arrow(DOWN)
        check("GetSelection", t.call(candidates, 10, [c.POINTER(t.DWORD)], c.byref(selection)))
        assert selection.value == 9, selection.value
        host.arrow(UP, control=True)
        check("GetSelection", t.call(candidates, 10, [c.POINTER(t.DWORD)], c.byref(selection)))
        assert selection.value == 0, selection.value
    host.press(ESC)
    assert host.store.content() == before
    print(f"PASS　{len(code)} 碼連續 Ctrl+右、候選刷新及逐項／整頁瀏覽。", flush=True)


def check_latency(host, count, cases):
    if not count:
        return
    for code, expected in cases:
        elapsed = []
        missed = 0
        for _ in range(count):
            host.type_keys(code[:-1])
            started = time.perf_counter_ns()
            host.type_keys(code[-1])
            assert host.ui_sink.updated_at >= started, f"{code!r} 最後一鍵未觸發候選更新"
            elapsed.append((host.ui_sink.updated_at - started) / 1_000_000)
            missed += expected not in host.previews()
            host.press(ESC)
        elapsed.sort()
        stats = "，".join(f"P{p} {elapsed[math.ceil(len(elapsed) * p / 100) - 1]:.2f} ms" for p in (50, 95, 99))
        print(f"暖機最後一鍵至 TSF UIElement 更新（{code}，{count} 筆）　{stats}，{missed} 筆未出現目標候選", flush=True)


def assert_appcontainer(fixture):
    kernel = c.WinDLL("kernel32", use_last_error=True)
    advapi = c.WinDLL("advapi32", use_last_error=True)
    kernel.GetCurrentProcess.restype = t.PTR
    kernel.CloseHandle.argtypes = [t.PTR]
    advapi.OpenProcessToken.argtypes = [t.PTR, t.DWORD, t.PPTR]
    advapi.GetTokenInformation.argtypes = [t.PTR, t.DWORD, t.PTR, t.DWORD, c.POINTER(t.DWORD)]
    token = t.PTR()
    if not advapi.OpenProcessToken(kernel.GetCurrentProcess(), 8, c.byref(token)):
        raise c.WinError(c.get_last_error())
    try:
        value, used = t.DWORD(), t.DWORD()
        if not advapi.GetTokenInformation(token, 29, c.byref(value), 4, c.byref(used)):
            raise c.WinError(c.get_last_error())
        assert value.value == 1, "宿主未以 AppContainer token 執行"
    finally:
        kernel.CloseHandle(token)
    try:
        (fixture / "data/dictionaries/custom.dict.yaml").read_bytes()
    except PermissionError:
        pass
    else:
        raise RuntimeError("AppContainer 可直接讀取私人測試詞表")


def pipe_request(pipe, flags, operation, payload=b""):
    kernel = c.WinDLL("kernel32", use_last_error=True)
    kernel.CreateFileW.argtypes = [c.c_wchar_p, t.DWORD, t.DWORD, t.PTR, t.DWORD, t.DWORD, t.PTR]
    kernel.CreateFileW.restype = t.PTR
    kernel.CloseHandle.argtypes = [t.PTR]
    for transfer in (kernel.ReadFile, kernel.WriteFile):
        transfer.argtypes = [t.PTR, t.PTR, t.DWORD, c.POINTER(t.DWORD), t.PTR]
    handle = kernel.CreateFileW(pipe, 0x00120003, 0, None, 3, 0, None)
    if handle == t.PTR(-1).value:
        raise c.WinError(c.get_last_error())
    try:
        request = struct.pack("<4sBBH", b"RI01", flags, operation, len(payload)) + payload
        written = t.DWORD()
        if not kernel.WriteFile(handle, c.create_string_buffer(request), len(request), c.byref(written), None):
            raise c.WinError(c.get_last_error())
        assert written.value == len(request)

        def read(length):
            out = bytearray()
            while len(out) < length:
                buf = c.create_string_buffer(length - len(out))
                received = t.DWORD()
                if not kernel.ReadFile(handle, buf, len(buf), c.byref(received), None):
                    raise c.WinError(c.get_last_error())
                assert received.value, "字庫服務回應不完整"
                out.extend(buf.raw[:received.value])
            return bytes(out)

        magic, status, count, length = struct.unpack("<4sIII", read(16))
        assert magic == b"RI01" and length <= 1024 * 1024
        return status, count, read(length)
    finally:
        kernel.CloseHandle(handle)


def check_concurrent_read(pipe):
    # 保持第一條連線嘅標頭未齊，第二條須先得到回覆，第一條仍可完成。
    header = struct.pack("<4sBBH", b"RI01", 0xE0, 10, 0)
    with open(pipe, "r+b", buffering=0) as pending:
        pending.write(header[:4])
        deadline = time.monotonic() + 0.5
        while True:
            try:
                result = pipe_request(pipe, 0xE0, 10)
                break
            except OSError as error:
                if error.winerror != 231 or time.monotonic() >= deadline:
                    raise
                time.sleep(0.002)
        assert result[0] == 0
        pending.write(header[4:])
        magic, status, count, size = struct.unpack("<4sIII", pending.read(16))
        assert magic == b"RI01" and (status, count, pending.read(size)) == result
    print("PASS　慢連線同新要求可獨立完成。", flush=True)


def check_mode_guard(pipe, fixture):
    # 只對測試自行啟動嘅隔離 Broker，父程序無載入測試 DLL。
    assert fixture.parent == (ROOT / "work/smart-tsf").resolve()
    startup = fixture / "data/setting/startup-mode.txt"
    initial = startup.read_bytes()
    before = pipe_request(pipe, 0xE0, 10)
    assert before[0] == 0
    for action in (1, 3, 11):
        status, _, _ = pipe_request(pipe, 0xE0 | action, 10)
        assert status == 4, f"未載入 TSF 嘅程序未被拒絕：{action}, {status}"
    assert pipe_request(pipe, 0xE0, 10) == before
    assert startup.read_bytes() == initial
    print("PASS　隔離 Broker 拒絕無 TSF 客戶端嘅模式同設定寫入。", flush=True)


def wait_for_broker(broker, pipe, asset_mode):
    request = json.dumps({"code": "ofvd", "locked": [], "position": None, "include_base": False}).encode()
    started = time.perf_counter()
    while time.perf_counter() - started < 20:
        if broker.poll() is not None:
            raise RuntimeError(f"隔離字庫程序啟動失敗，結束碼 {broker.returncode}")
        try:
            status, _, body = pipe_request(pipe, 0x80, 15, request)
        except OSError as error:
            if error.winerror not in (2, 109, 231, 232):
                raise
        else:
            if status == 0:
                matches = json.loads(body[8 + struct.unpack_from("<I", body)[0]:])
                if asset_mode == "no-words" and matches == []:
                    return
                if isinstance(matches, list) and any(item["text"] == "你好" for item in matches):
                    elapsed = (time.perf_counter() - started) * 1000
                    print(f"隔離字庫冷啟動至首次取得整句候選　{elapsed:.0f} ms", flush=True)
                    return
        time.sleep(.1)
    raise TimeoutError("隔離字庫未能提供需要的智能組句候選")


def check_word_matches(pipe):
    for history, group, expected in [("模", 0, "擬"), ("模擬", 1, "器")]:
        status, count, body = pipe_request(pipe, 0, 16, history.encode())
        assert status == 0 and count == 2, (status, count)
        matches = []
        for _ in range(count):
            size, = struct.unpack_from("<I", body)
            matches.append(body[4:4 + size].decode())
            body = body[4 + size:]
        assert not body and expected in matches[group], history
        if history == "模":
            assert not matches[1] and "在" not in matches[0]
    print("PASS: Broker 按一至兩字前文查完整詞條。", flush=True)


def check_jyutping_readings(pipe, asset_mode):
    def match_entries(body, count):
        private_count, private_size = struct.unpack_from("<II", body)
        assert not private_count and private_size == 8
        order = len(body) - 8
        cursor = 8 + private_size
        entries = []
        for _ in range(count * 2):
            length = struct.unpack_from("<I", body, cursor)[0]
            cursor += 4
            entries.append(body[cursor:cursor + length].decode("utf-8"))
            cursor += length
        assert cursor == order
        return entries[:count], entries[count:]

    for code, reading in ((b"haangvv", "haang4"), (b"hongvv", "hong4")):
        status, count, body = pipe_request(pipe, 0x18, 14, code)
        assert status == 0
        entries, readings = match_entries(body, count)
        assert readings[entries.index("行")] == reading

    if asset_mode != "no-words":
        request = {"code": "nganvv'hongvv", "locked": [], "position": None,
                   "include_base": False, "include_readings": True}
        status, _, body = pipe_request(pipe, 0x88, 15, json.dumps(request).encode())
        assert status == 0
        base_size = struct.unpack_from("<I", body)[0]
        rows = json.loads(body[8 + base_size:])
        bank = next(item for item in rows if item["text"] == "銀行")
        assert [part["reading"] for part in bank["parts"]] == ["ngan4", "hong4"]
    print("PASS　Broker 候選保留實際粵拼讀音。", flush=True)


def check_long_sentence(pipe):
    """指定聲調核對首選，無調只核對完整句子有冇出現。"""
    code = "nin'hing'si'bin'zin'jin'ceot'sik'dik'gwan'si'coi'waa'cang'haau'lik'jyu'do'go'au'zau'gwok'gaa"
    expected = "年輕士兵展現出色的軍事才華曾效力於多個歐洲國家"
    for spelling, require_first in ((code.replace("'jyu'", "'jyuv'"), True), (code, False)):
        request = {"code": spelling, "locked": [], "position": None,
                   "include_base": False, "include_readings": True}
        payload = json.dumps(request).encode()
        for _ in range(3):
            started = time.perf_counter()
            status, _, body = pipe_request(pipe, 0x88, 15, payload)
            elapsed = (time.perf_counter() - started) * 1000
            assert status == 0, status
            rows = json.loads(body[8:])
            if rows != "time":
                break
        assert isinstance(rows, list) and rows, rows
        texts = [row["text"] for row in rows]
        assert expected in texts, (spelling, expected, texts)
        if require_first:
            assert texts[0] == expected, (spelling, expected, texts)
        print(f"PASS　{len(spelling)} 鍵粵拼長句，Broker 往返 {elapsed:.2f} ms", flush=True)


def report_broker_memory(server):
    class Counters(c.Structure):
        _fields_ = [("size", t.DWORD), ("faults", t.DWORD)] + [
            (name, c.c_size_t) for name in (
                "peak_working", "working", "peak_pool_paged", "pool_paged",
                "peak_pool_nonpaged", "pool_nonpaged", "commit", "peak_commit", "private",
            )
        ]

    counters = Counters()
    counters.size = c.sizeof(counters)
    get_memory = c.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    get_memory.argtypes = [t.PTR, c.POINTER(Counters), t.DWORD]
    get_memory.restype = c.c_int
    if not get_memory(int(server._handle), c.byref(counters), counters.size):
        raise c.WinError(c.get_last_error())
    print(f"暖機 Broker　工作集 {counters.working / 1048576:.1f} MiB，"
          f"私有認可 {counters.private / 1048576:.1f} MiB", flush=True)


def check_word_reload(pipe, fixture):
    words = fixture / "data/dictionaries/jyut6ping3.words.dict.csv.json"
    request = {"code": "ngoxx'ngoxx", "locked": [], "position": None,
               "include_base": False, "include_readings": True}
    payload = json.dumps(request).encode()

    def candidates():
        status, _, body = pipe_request(pipe, 0x8C, 15, payload)
        assert status == 0, status
        return json.loads(body[8:])

    def wait_for(predicate):
        end = time.perf_counter() + 5
        while time.perf_counter() < end:
            if predicate(candidates()):
                return
            time.sleep(.125)
        raise AssertionError("Broker 未跟隨組句詞庫變更")

    assert all(row["text"] != "日月" for row in candidates())
    staged = words.with_suffix(".staged")
    staged.write_text('{"日月":{"ngo5 ngo5":999999}}', encoding="utf-8")
    staged.replace(words)
    wait_for(lambda rows: rows and rows[0]["text"] == "日月")
    words.unlink()
    wait_for(lambda rows: rows == [])
    print("PASS　Broker 即時換用組句詞庫，移除詞表後恢復普通查碼。", flush=True)


def stage_fixture(fixture, dll, broker, asset_mode):
    outputs = fixture / "outputs"
    outputs.mkdir()
    version = (ROOT / "release-version.txt").read_text(encoding="utf-8").strip()
    staged_dll = outputs / f"oxide_ime_{version}.dll"
    # 開發版測試目錄使用與正式執行檔名稱相同的 Broker 身分規則。
    broker_name = broker.name if broker.name.startswith("oxide_ime_broker_v") else f"oxide_ime_broker_{version}.exe"
    staged_broker = outputs / broker_name
    shutil.copy2(dll, staged_dll)
    shutil.copy2(broker, staged_broker)
    templates = ROOT / "assets/templates"
    shutil.copytree(templates / "t2s", fixture / "assets/templates/t2s")
    dictionaries = fixture / "data/dictionaries"
    dictionaries.mkdir(parents=True)
    for name in ("cangjie3.dict.yaml", "stroke.dict.yaml", "jyut6ping3.chars.dict.csv.json", "common-rank.txt", "homophone.fuzzy.yaml"):
        shutil.copy2(templates / name, dictionaries / name)
    private_text = PRIVATE_TEXT.replace("\n", "\\n")
    (dictionaries / "custom.dict.yaml").write_text(f"---\n...\n{private_text}\tmynote\n", encoding="utf-8")
    settings = fixture / "data/setting"
    settings.mkdir()
    (settings / "startup-mode.txt").write_text("zh\n", encoding="utf-8")
    if asset_mode != "no-words":
        name = "jyut6ping3.words.dict.csv.json"
        shutil.copy2(templates / name, dictionaries / name)
        models = fixture / "assets/models"
        models.mkdir(parents=True)
        if asset_mode == "all-assets":
            shutil.copy2(ROOT / "assets/models/hk-candidate.bin", models)
        elif asset_mode == "bad-model":
            (models / "hk-candidate.bin").write_bytes(b"OXCHLM01")
    return staged_dll, staged_broker


def run_appcontainer(fixture, args, python_root):
    from msvcrt import get_osfhandle

    kernel, userenv, advapi = sandbox.configure_api()
    name = "OxideImeSmartTsfTest-" + uuid.uuid4().hex
    sid = t.PTR()
    check("CreateAppContainerProfile", userenv.CreateAppContainerProfile(name, name, "Oxide IME TSF fixture", None, 0, c.byref(sid)))
    try:
        runtime, tests = fixture / "runtime", fixture / "tests"
        sandbox.prepare_runtime(runtime, python_root)
        tests.mkdir()
        for source in (Path(__file__), Path(t.__file__), Path(sandbox.__file__)):
            shutil.copy2(source, tests)
        sandbox.grant_read(runtime, True)
        sandbox.grant_read(tests, True)
        sandbox.grant_read(args[0])
        with (fixture / "host.log").open("w+b") as output, open(os.devnull, "rb") as input_file:
            inputs = [get_osfhandle(file.fileno()) for file in (input_file, output)]
            for handle in inputs:
                if not kernel.SetHandleInformation(handle, 1, 1):
                    raise c.WinError(c.get_last_error())
            executable = runtime / "python.exe"
            arguments = [str(executable), "-X", "utf8", "-u", str(tests / Path(__file__).name), *map(str, args), "--appcontainer"]
            pid, status = start_appcontainer(kernel, sid, executable, arguments, fixture, inputs)
            output.seek(0)
            print(output.read().decode("utf-8", errors="replace").replace("\r\n", "\n"), end="", flush=True)
            if status:
                raise RuntimeError(f"AppContainer 宿主結束碼 {status}")
            return pid
    finally:
        advapi.FreeSid(sid)
        check("DeleteAppContainerProfile", userenv.DeleteAppContainerProfile(name))


def start_appcontainer(kernel, sid, executable, arguments, directory, std_handles):
    size = c.c_size_t()
    kernel.InitializeProcThreadAttributeList(None, 1, 0, c.byref(size))
    attributes = c.create_string_buffer(size.value)
    if not kernel.InitializeProcThreadAttributeList(attributes, 1, 0, c.byref(size)):
        raise c.WinError(c.get_last_error())
    process = sandbox.ProcessInformation()
    try:
        capabilities = sandbox.SecurityCapabilities(sid, None, 0, 0)
        if not kernel.UpdateProcThreadAttribute(attributes, 0, 0x00020009, c.byref(capabilities), c.sizeof(capabilities), None, None):
            raise c.WinError(c.get_last_error())
        startup = sandbox.StartupInfoEx()
        startup.base.size = c.sizeof(startup)
        startup.base.flags = 0x100
        startup.base.stdin, startup.base.stdout = std_handles
        startup.base.stderr = startup.base.stdout
        startup.attributes = c.cast(attributes, t.PTR)
        command = c.create_unicode_buffer(subprocess.list2cmdline(arguments))
        if not kernel.CreateProcessW(str(executable), command, None, None, True, 0x08080000, None,
                                     str(directory), c.byref(startup.base), c.byref(process)):
            raise c.WinError(c.get_last_error())
        if kernel.WaitForSingleObject(process.process, 45_000) != 0:
            raise TimeoutError("AppContainer TSF 宿主逾時")
        result = t.DWORD()
        if not kernel.GetExitCodeProcess(process.process, c.byref(result)):
            raise c.WinError(c.get_last_error())
        return process.pid, result.value
    finally:
        if process.process:
            if kernel.WaitForSingleObject(process.process, 0) != 0:
                kernel.TerminateProcess(process.process, 1)
                kernel.WaitForSingleObject(process.process, 5_000)
            kernel.CloseHandle(process.process)
            kernel.CloseHandle(process.thread)
        kernel.DeleteProcThreadAttributeList(attributes)


def check_diagnostics(pids):
    ns = {"e": "http://schemas.microsoft.com/win/2004/08/events/event"}
    pid_filter = " or ".join(f"@ProcessID={pid}" for pid in pids)
    query = f"*[System[Execution[{pid_filter}] and TimeCreated[timediff(@SystemTime) <= 120000]]]"
    operations = []
    forbidden = [entry for pair in SMART_CASES for entry in pair] + ["mynote", PRIVATE_TEXT[:4], "測試尾行", "模", "ukuuk"]
    for name in ("Operational", "Diagnostic"):
        command = ["wevtutil.exe", "qe", f"OxideIme/{name}", f"/q:{query}", "/f:xml", "/e:Events"]
        result = subprocess.run(command, capture_output=True, timeout=10)
        if result.returncode:
            print(f"略過事件內容核對　無法讀取 OxideIme/{name}（{result.returncode}）", flush=True)
            continue
        root = ET.fromstring(result.stdout.strip())
        for entry in root.findall("e:Event/e:EventData", ns):
            fields = {node.get("Name"): node.text or "" for node in entry}
            calls, details = fields["Operation"], json.loads(fields["Details"])
            assert all(type(value) is int for value in details.values()), fields
            payload = " ".join(fields.values())
            assert not any(text in payload for text in forbidden), fields
            operations.append(calls)
    if "smart_lookup" in operations:
        print(f"PASS　{len(operations)} 筆隔離程序事件的診斷欄位只含數值，未出現測試原碼或文字。", flush=True)
    else:
        print("未擷取到 smart_lookup 診斷事件。", flush=True)


def cleanup_registry(pipe):
    root = "Software\\RustIme\\" + pipe.rsplit("-", 1)[-1]
    sessions = root + "\\Logons"
    view = winreg.KEY_WOW64_64KEY
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, sessions, 0, winreg.KEY_READ | view) as key:
            names = [winreg.EnumKey(key, i) for i in range(winreg.QueryInfoKey(key)[0])]
        for name in names:
            winreg.DeleteKeyEx(winreg.HKEY_CURRENT_USER, sessions + "\\" + name, view)
        winreg.DeleteKeyEx(winreg.HKEY_CURRENT_USER, sessions, view)
    except FileNotFoundError:
        pass
    try:
        winreg.DeleteKeyEx(winreg.HKEY_CURRENT_USER, root, view)
    except FileNotFoundError:
        pass


def run_desktop(args):
    command = [sys.executable, "-X", "utf8", "-u", str(Path(__file__).resolve()), *map(str, args)]
    with subprocess.Popen(command) as host:
        try:
            if host.wait(timeout=45):
                raise subprocess.CalledProcessError(host.returncode, command)
            return host.pid
        finally:
            if host.poll() is None:
                host.terminate()
                host.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dll", type=Path)
    parser.add_argument("broker", type=Path, nargs="?")
    parser.add_argument("--asset-mode", choices=("all-assets", "no-words", "no-model", "bad-model"), default="all-assets")
    parser.add_argument("--samples", type=int, default=40)
    parser.add_argument("--appcontainer", action="store_true")
    parser.add_argument("--python-root", type=Path, default=Path(sys.base_prefix))
    parser.add_argument("--child", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--peer", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.child:
        exercise(args.dll, args.asset_mode, args.samples, args.appcontainer, args.peer)
        return
    if args.samples < 0:
        parser.error("--samples 必須大於或等於 0")
    if not args.broker:
        parser.error("請指定已建置的 Broker EXE")
    kernel, _, _ = sandbox.configure_api()
    work = ROOT / "work/smart-tsf"
    work.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="fixture-", dir=work) as directory:
        fixture = Path(directory).resolve()
        dll, broker = stage_fixture(fixture, args.dll.resolve(strict=True), args.broker.resolve(strict=True), args.asset_mode)
        pipe = sandbox.get_pipe_name(kernel, fixture)
        server = subprocess.Popen([str(broker)], creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            wait_for_broker(server, pipe, args.asset_mode)
            if args.asset_mode == "all-assets":
                check_concurrent_read(pipe)
                check_mode_guard(pipe, fixture)
                check_word_matches(pipe)
            check_jyutping_readings(pipe, args.asset_mode)
            # 排名錯誤仍須令測試失敗，但唔應阻止其餘宿主及重啟驗證。
            ranking_error = None
            if args.asset_mode == "all-assets":
                try:
                    check_long_sentence(pipe)
                except AssertionError as error:
                    ranking_error = error
                    print(f"長句驗收失敗　{error}", flush=True)
            child_args = [dll, "--child", "--asset-mode", args.asset_mode, "--samples", str(args.samples)]
            if args.appcontainer:
                pid = run_appcontainer(fixture, child_args, args.python_root)
            else:
                pid = run_desktop(child_args)
            initial_server = server.pid
            server.terminate()
            server.wait(timeout=5)
            server = subprocess.Popen([str(broker)], creationflags=subprocess.CREATE_NO_WINDOW)
            wait_for_broker(server, pipe, args.asset_mode)
            peer = run_desktop([*child_args, "--peer"])
            report_broker_memory(server)
            if args.asset_mode == "all-assets" and not args.appcontainer:
                check_word_reload(pipe, fixture)
            check_diagnostics((initial_server, server.pid, pid, peer))
            if ranking_error is not None:
                raise ranking_error
        finally:
            if server.poll() is None:
                server.terminate()
                server.wait(timeout=5)
            cleanup_registry(pipe)


if __name__ == "__main__":
    main()
