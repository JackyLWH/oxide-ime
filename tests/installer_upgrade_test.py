"""用無權限、無登錄的 Inno 測試包執行正式安裝前檢查及舊卸載程序。"""
from hashlib import sha256
from pathlib import Path
import json
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
WORK = ROOT / "work/install3"
FLAGS = ["/VERYSILENT", "/NORESTART", "/SUPPRESSMSGBOXES", "/SP-"]
RELEASE = (ROOT / "release-version.txt").read_text(encoding="utf-8").strip()
MAINTENANCE = f"oxide_ime_maintenance_{RELEASE}.exe"
DATA_CLEANUP = f"{MAINTENANCE} --cleanup-legacy-data"

SETUP = r"""
[Setup]
AppName=Oxide Upgrade Fixture
AppId=OxideUpgradeFixture-{#Fixture}
AppVersion=1
DefaultDirName={src}\{param:CASE}\OxideIME
SetupArchitecture=x64
ArchitecturesInstallIn64BitMode=x64os
PrivilegesRequired=lowest
UsePreviousAppDir=no
CreateUninstallRegKey=no
CloseApplications=no
RestartApplications=no
OutputDir=.
OutputBaseFilename={#Fixture}
Compression=none
"""

OLD = SETUP + r"""
[Files]
Source: "stub"; DestDir: "{app}\bin"; DestName: "oxide_ime_maintenance_{param:VERSION}.exe"

[Code]
function InitializeUninstall: Boolean;
begin
  Result := not FileExists(ExpandConstant('{app}\..\fail-uninstall'));
end;
"""

# 真正執行 PrepareToInstall 和打包的舊卸載程式。登錄、維護程式及對話框
# 都由隔離介面取代，不查詢本機安裝，不執行實際的 Maintenance。
STUBS = r"""
function Scenario: String;
begin
  Result := ExpandConstant('{param:CASE}');
end;

function Version: String;
begin
  Result := ExpandConstant('{param:VERSION}');
end;

procedure Trace(const Message: String);
begin
  if not SaveStringToFile(ExpandConstant('{src}\{param:CASE}\trace'), Message + #13#10, True) then
    RaiseException('trace');
end;

function FixtureKey(Root: Integer; const Key: String): Boolean;
begin
  Result := (Root = HKLM64) and
    (Key = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{4F7BC212-59FE-424E-80CF-B13713B28EDA}_is1') and
    (Version <> '') and (Scenario <> 'missing') and
    ((Scenario = 'stale') or FileExists(ExpandConstant('{app}\unins000.dat')));
end;

function FixtureQuery(Root: Integer; const Key, Name: String; var Value: String): Boolean;
begin
  if (Key = ClassKey) and FileExists(ExpandConstant('{app}\unins000.dat')) then begin
    Value := ExpandConstant('{app}\bin\oxide_ime_') + Version;
    if Scenario = 'mismatch' then Value := ExpandConstant('{app}\bin\oxide_ime_{#Release}');
    if Root = HKLM32 then Value := Value + '_x86';
    Value := Value + '.dll';
    Result := True;
    exit;
  end;
  Result := FixtureKey(Root, Key);
  if not Result then exit;
  if Name = 'DisplayVersion' then Value := Version
  else if Name = 'Inno Setup: App Path' then Value := ExpandConstant('{app}')
  else if Name = 'UninstallString' then begin
    Value := '"' + ExpandConstant('{app}\unins000.exe') + '"';
    if Scenario = 'foreign' then Value := Value + ' /other';
  end else Result := False;
end;

function FixtureSilent: Boolean;
begin
  Result := Scenario = 'silent';
end;

function Ask(const Text: String; Typ: TMsgBoxType; Buttons: Integer): Integer;
begin
  Trace('ask');
  if (Buttons and MB_DEFBUTTON2) = 0 then RaiseException('unsafe default');
  if Scenario = 'no' then Result := IDNO
  else if Scenario = 'cancel' then Result := IDCANCEL
  else Result := IDYES;
end;

procedure ManageInstall(const Exe, Arguments: String);
begin
  Trace(ExtractFileName(Exe) + ' ' + Arguments);
  if (Scenario = 'locked-data') and (Arguments = '--cleanup-legacy-data') then
    RaiseException('locked data');
  if (Scenario = 'fail-clean') and (Pos('--unregister', Arguments) = 1) then
    RaiseException('cleanup failed');
end;
"""


def compile_fixture(directory, name, script):
    source = directory / f"{name}.iss"
    source.write_text(f'#define Fixture "{name}"\n' + script, encoding="utf-8-sig")
    subprocess.run(["iscc", "/Q", "/NI", str(source)], check=True, cwd=directory)


def new_script():
    source = (ROOT / "scripts/setup.iss").read_text(encoding="utf-8-sig")
    header = source[:source.index("[Setup]")]
    files = "\n".join(line for line in source.splitlines() if line.startswith((
        'Source: "{#Assets}\\templates', 'Source: "{#Assets}\\models',
        'Source: "{#TemplateManifest}', 'Source: "{#Binaries}\\{#Maintenance}')))
    code = source[source.index("[Code]"):source.index("procedure CurStepChanged")]
    code = code[:code.index("function HasTermes")] + """
procedure InitializeWizard;
begin
""" + code[code.index("  Binaries[0].Name"):code.index("  FullUninstall :=")] + """
end;

procedure RequestFonts(const MaintenanceExe: String);
begin
end;
procedure StartSession(const Exe: String);
begin
  RaiseException('unexpected session');
end;
""" + code[code.index("procedure ResumePreviousSession"):]
    code = (code.replace(r"{autopf}\OxideIME", "{app}")
            .replace(r"Global\OxideIme.Installing", "Local\\OxideFixture-" + WORK.name)
            .replace("RegQueryStringValue(", "FixtureQuery(")
            .replace("RegKeyExists(", "FixtureKey(")
            .replace("WizardSilent", "FixtureSilent")
            .replace("MsgBox(", "Ask("))
    code = code.replace("procedure EndRuntimeOperation;", STUBS + "\nprocedure EndRuntimeOperation;")
    # 禁止任何未隔離的外部操作。唯一允許啟動的是本測試生成的 Inno 卸載程式。
    assert not re.search(r"\b(?:Reg\w+|ExecAsOriginalUser|ExecAndCapture\w*|Download\w*)\(", code)
    return (f'#define Assets "{ASSETS}"\n' + f'#define Release "{RELEASE}"\n' + r"""
#define Binaries "."
#define TemplateManifest "manifest.json"
""" + header + SETUP + "Uninstallable=no\n[Files]\n" + files + "\n" + code + r"""
procedure CurStepChanged(CurStep: TSetupStep);
var
  Names: TArrayOfString;
  I: Integer;
begin
  if CurStep = ssPostInstall then begin
    if not LoadStringsFromFile(ExpandConstant('{src}\files'), Names) then RaiseException('files');
    for I := 0 to GetArrayLength(Names) - 1 do
      Trace(GetSHA256OfFile(ExpandConstant('{tmp}\oxide-seed\') + Names[I]));
  end;
end;
""")


class UpgradeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        WORK.mkdir(parents=True, exist_ok=True)
        # 只保留每個案例的安裝日誌和操作紀錄，避免每次留下多份模型及卸載程式。
        scratch = tempfile.TemporaryDirectory(dir=WORK, prefix="fixture-")
        cls.addClassCleanup(scratch.cleanup)
        cls.root = Path(scratch.name)
        cls.logs = WORK / "logs" / cls.root.name
        for file in ["stub", MAINTENANCE, f"oxide_ime_broker_{RELEASE}.exe",
                     f"oxide_ime_{RELEASE}.dll", f"oxide_ime_{RELEASE}_x86.dll"]:
            (cls.root / file).write_bytes(b"fixture only")
        templates = ASSETS / "templates"
        cls.inventory = {p.relative_to(templates).as_posix(): sha256(p.read_bytes()).hexdigest()
                         for p in sorted(templates.rglob("*")) if p.is_file()}
        if cls.inventory != json.loads((ASSETS / "dictionary-build/manifest.json").read_bytes()):
            raise AssertionError("安裝範本與 GitHub 成品清單不符")
        if any(name.startswith("build/") for name in cls.inventory):
            raise AssertionError("安裝包不應包含字庫生成材料")
        (cls.root / "manifest.json").write_text(json.dumps(cls.inventory), encoding="utf-8")
        cls.inventory[".oxide-package.json"] = sha256((cls.root / "manifest.json").read_bytes()).hexdigest()
        (cls.root / "files").write_text("\n".join(cls.inventory), encoding="ascii")
        compile_fixture(cls.root, "old", OLD)
        compile_fixture(cls.root, "new", new_script())

    def check_install(self, case, version, expected, success):
        directory = self.root / case
        directory.mkdir()
        self.addCleanup(self.save_evidence, directory)
        app = directory / "OxideIME"
        args = [*FLAGS, f"/CASE={case}", f"/VERSION={version}"]
        if version:
            subprocess.run([self.root / "old.exe", *args], check=True, timeout=30)
            self.assertTrue((app / "unins000.exe").is_file())
        if case == "fail-uninstall":
            (directory / case).touch()
        if case in ("residue", "orphan"):
            (app / "bin").mkdir(parents=True, exist_ok=True)
            (app / "bin/oxide_ime_v2.1.dll").touch()
        result = subprocess.run([self.root / "new.exe", *args, f"/LOG={directory / 'setup.log'}"], timeout=30)
        trace = directory / "trace"
        lines = trace.read_text(encoding="ascii").splitlines() if trace.exists() else []
        model = app / "bin/hk-candidate.bin"
        self.assertEqual(result.returncode == 0, success, directory)
        self.assertEqual(model.exists(), success)
        if case in ("residue", "orphan", "stale", "fail-uninstall"):
            log = (directory / "setup.log").read_text(encoding="utf-8-sig")
            failure = next(line for line in log.splitlines() if "PrepareToInstall failed:" in line)
            if case in ("residue", "orphan"):
                self.assertIn("oxide_ime_v2.1.dll", failure)
                self.assertIn("重新啟動 Windows", log)
                self.assertIn("再次執行", log)
            else:
                self.assertIn("卸載登錄" if case == "stale" else "退出碼", failure)
                self.assertNotIn("重新啟動 Windows", log)
        if success:
            expected += [f"{MAINTENANCE} --prepare-install", *self.inventory.values()]
            self.assertEqual(model.read_bytes(), (ASSETS / "models/hk-candidate.bin").read_bytes())
        self.assertEqual(lines, expected, directory)
        if version:
            self.assertEqual((app / "unins000.exe").exists(), case not in ("yes", "stale", "residue", "v1.0", "v1.1", "v12"))

    def save_evidence(self, directory):
        destination = self.logs / directory.name
        destination.mkdir(parents=True, exist_ok=True)
        for name in ("setup.log", "trace"):
            source = directory / name
            if source.is_file():
                shutil.copy2(source, destination / name)

    def test_remove_all_before_install(self):
        for case, version in [("yes", "v2.1"), ("v12", "v1.2")]:
            with self.subTest(case=case):
                self.check_install(case, version, ["ask", DATA_CLEANUP,
                    f"oxide_ime_maintenance_{version}.exe --unregister --remove-user-data --remove-fonts"], True)

    def test_early_versions_without_cleanup_options(self):
        for version in ("v1.0", "v1.1"):
            with self.subTest(version=version):
                self.check_install(version, version, ["ask", DATA_CLEANUP,
                    f"oxide_ime_maintenance_{version}.exe --unregister"], True)

    def test_consent_required(self):
        for case in ["no", "cancel", "silent"]:
            with self.subTest(case=case):
                self.check_install(case, "v2.1", [] if case == "silent" else ["ask"], False)

    def test_stop_on_failure_or_incomplete_uninstall(self):
        for case in ["fail-clean", "fail-uninstall", "stale", "residue"]:
            with self.subTest(case=case):
                self.check_install(case, "v2.1", ["ask", DATA_CLEANUP,
                    "oxide_ime_maintenance_v2.1.exe --unregister --remove-user-data --remove-fonts"], False)

    def test_locked_data_stops_before_old_uninstaller_can_forget_custom_directory(self):
        self.check_install("locked-data", "v2.1", ["ask", DATA_CLEANUP], False)

    def test_next_run_after_uninstaller_left_a_dll(self):
        self.check_install("orphan", "", [], False)

    def test_reject_untrusted_or_malformed_metadata(self):
        for case in ["missing", "mismatch", "foreign", "invalid"]:
            with self.subTest(case=case):
                self.check_install(case, "v2.1x" if case == "invalid" else "v2.1", [], False)

    def test_new_and_current_versions(self):
        for case, version in [("new", ""), ("upgrade", "v3.0"), ("upgrade31", "v3.1"), ("same", RELEASE), ("later", "v10.0")]:
            with self.subTest(case=case):
                self.check_install(case, version, [], True)


if __name__ == "__main__":
    unittest.main()
