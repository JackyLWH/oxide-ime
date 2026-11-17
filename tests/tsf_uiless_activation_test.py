"""以真實 TSF 只啟用 UIElement 的執行緒驗證已註冊的輸入法。"""
import ctypes as c
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.dont_write_bytecode=True
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / 'tests'))
import tsf_real_store_test as t

root = Path(__file__).resolve().parent.parent
default_dll = root / 'outputs' / 'rust_ime_stage22.dll'
if '--test-fixture' not in sys.argv:
    source = Path(sys.argv[1] if len(sys.argv) > 1 else default_dll).resolve()
    workspace = root / 'work'
    workspace.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='tsf-uiless-', dir=workspace) as directory:
        fixture = Path(directory)
        (fixture / 'data').mkdir()
        (fixture / 'outputs').mkdir()
        (fixture / 'data' / 'cangjie3.dict.yaml').write_text('---\n...\n日\ta\n', encoding='utf-8')
        (fixture / 'data' / 'cangjie3_custom.dict.yaml').write_text('---\n...\n', encoding='utf-8')
        dll = fixture / 'outputs' / source.name
        shutil.copy2(source, dll)
        subprocess.run([sys.executable, str(Path(__file__).resolve()), str(dll), '--test-fixture'], check=True)
    sys.exit(0)

ole=c.WinDLL('ole32')
ole.CoInitializeEx.argtypes=[t.PTR,t.DWORD]; ole.CoInitializeEx.restype=t.HR
ole.CoCreateInstance.argtypes=[c.POINTER(t.Guid),t.PTR,t.DWORD,c.POINTER(t.Guid),t.PPTR]; ole.CoCreateInstance.restype=t.HR
ole.CoRegisterClassObject.argtypes=[c.POINTER(t.Guid),t.PTR,t.DWORD,t.DWORD,c.POINTER(t.DWORD)]; ole.CoRegisterClassObject.restype=t.HR
t.checked('CoInitializeEx',ole.CoInitializeEx(None,2))
dll=c.WinDLL(str(Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else default_dll))
dll.DllGetClassObject.argtypes=[c.POINTER(t.Guid),c.POINTER(t.Guid),t.PPTR]; dll.DllGetClassObject.restype=t.HR
factory=t.PTR(); t.checked('Factory',dll.DllGetClassObject(c.byref(t.OUR_CLSID),c.byref(t.ICLASSFACTORY),c.byref(factory)))
proxy=t.FactoryProxy(factory); reg=t.DWORD()
t.checked('Register class',ole.CoRegisterClassObject(c.byref(t.OUR_CLSID),proxy.ptr,1,1,c.byref(reg)))
manager=t.create_com(ole,'529a9e6b-6587-4f23-ab9e-9c7d683e3c50','3e90ade3-7594-4cb0-bb58-69628f5f458c')
client=t.DWORD(); t.checked('ActivateEx UIElement only',t.call(manager,14,[c.POINTER(t.DWORD),t.DWORD],c.byref(client),4))
flags=t.DWORD(); t.checked('GetActiveFlags',t.call(manager,15,[c.POINTER(t.DWORD)],c.byref(flags))); print('flags:',hex(flags.value))
document=t.PTR(); t.checked('Document',t.call(manager,5,[t.PPTR],c.byref(document)))
store=t.MemoryTextStore(); context=t.PTR(); cookie=t.DWORD()
t.checked('Context',t.call(document,3,[t.DWORD,t.DWORD,t.PTR,t.PPTR,c.POINTER(t.DWORD)],client.value,0,store.ptr,c.byref(context),c.byref(cookie)))
t.checked('Push',t.call(document,4,[t.PTR],context)); t.checked('Focus',t.call(manager,8,[t.PTR],document))
profiles=t.create_com(ole,'33c53a50-f456-4884-b049-85fd643ecfed','71c6e74c-0f28-11d8-a82a-00065b84435c')
hr=t.call(profiles,3,[t.DWORD,c.c_uint16,c.POINTER(t.Guid),c.POINTER(t.Guid),t.PTR,t.DWORD],1,0x0404,c.byref(t.OUR_CLSID),c.byref(t.PROFILE),None,0x10000004)
print('ActivateProfile:',t.hr_text(hr),'text service created:',bool(proxy.processor),flush=True)
if not proxy.processor:
    raise RuntimeError('Windows 未在 UIElement 專用執行緒啟用此文字服務')
if proxy.processor:
    status,sink=t.query(proxy.processor,t.IKEYEVENTSINK)
    t.checked('Query key sink',status)
    def key(slot,value):
        eaten=t.LONG()
        status=t.call(sink,slot,[t.PTR,c.c_size_t,c.c_ssize_t,c.POINTER(t.LONG)],context,value,0,c.byref(eaten))
        t.checked(f'Key event {slot}',status)
        return eaten.value
    key(4,0x10); key(5,0x10); key(7,0x10)
    wants=key(4,0x41); handled=key(6,0x41)
    print('中文按鍵接收：',wants,handled,'組字內容：',repr(store.content()),flush=True)
    if wants != 1 or handled != 1 or store.content() != '日':
        raise RuntimeError('UI-less 已建立文字服務，但未能處理中文組字')
    t.release(sink)
t.call(manager,8,[t.PTR],None); t.call(document,5,[t.DWORD],1)
t.release(context); t.release(document); t.call(manager,4,[])
if proxy.processor:t.release(proxy.processor)
t.release(manager); t.release(profiles); ole.CoRevokeClassObject(reg.value); t.release(factory); ole.CoUninitialize()
