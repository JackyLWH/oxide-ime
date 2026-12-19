#define AppName "Oxide IME"
#define DLL "oxide_ime_" + Release + ".dll"
#define DLLx86 "oxide_ime_" + Release + "_x86.dll"
#define Broker "oxide_ime_broker_" + Release + ".exe"
#define Maintenance "oxide_ime_maintenance_" + Release + ".exe"
#define Model "hk-candidate.bin"
#define DLLHash GetSHA256OfFile(Binaries + "\" + DLL)
#define DLLx86Hash GetSHA256OfFile(Binaries + "\" + DLLx86)
#define BrokerHash GetSHA256OfFile(Binaries + "\" + Broker)
#define MaintenanceHash GetSHA256OfFile(Binaries + "\" + Maintenance)
#define ModelHash GetSHA256OfFile(Assets + "\models\" + Model)
#define TemplatesHash GetSHA256OfFile(TemplateManifest)
#ifndef SetupFileName
#define SetupFileName "OxideIme-Setup-" + Release
#endif

[Setup]
AppId={{4F7BC212-59FE-424E-80CF-B13713B28EDA}
AppName={#AppName}
AppVersion={#Release}
VersionInfoVersion={#AppNumber}.0
DefaultDirName={autopf}\OxideIME
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=admin
SetupArchitecture=x64
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.19041
CloseApplications=no
RestartApplications=no
SetupIconFile=..\assets\oxide-ime.ico
UninstallDisplayIcon={app}\bin\{#DLL}
WizardStyle=modern
OutputDir={#OutputFolder}
OutputBaseFilename={#SetupFileName}
Compression=lzma2
SolidCompression=yes
SetupLogging=yes
SetupMutex=Global\OxideIme.Setup
ArchiveExtraction=full

[Languages]
Name: "zhTW"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"

[Files]
Source: "{#Binaries}\{#DLL}"; DestDir: "{app}\bin"; Flags: ignoreversion uninsrestartdelete; Check: CopyBinary(0)
Source: "{#Binaries}\{#DLLx86}"; DestDir: "{app}\bin"; Flags: ignoreversion uninsrestartdelete; Check: CopyBinary(1)
Source: "{#Binaries}\{#Broker}"; DestDir: "{app}\bin"; Flags: ignoreversion uninsrestartdelete; Check: CopyBinary(2)
Source: "{#Binaries}\{#Maintenance}"; DestDir: "{app}\bin"; Flags: ignoreversion uninsrestartdelete; Check: CopyBinary(3)
Source: "{#Assets}\models\{#Model}"; DestDir: "{app}\bin"; Flags: ignoreversion uninsrestartdelete; Check: CopyBinary(4)
Source: "..\LICENSE"; DestDir: "{app}\licenses"; DestName: "Oxide-IME-MIT.txt"; Flags: ignoreversion
Source: "{#Licenses}\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#Assets}\templates\*"; DestDir: "{tmp}\oxide-seed"; Flags: ignoreversion recursesubdirs deleteafterinstall
Source: "{#TemplateManifest}"; DestDir: "{tmp}\oxide-seed"; DestName: ".oxide-package.json"; Flags: ignoreversion deleteafterinstall
Source: "{#Assets}\oxide-ime.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\通用操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\倉頡／速成操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\筆劃操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\粵拼操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion

[Messages]
FinishedLabel=已完成安裝，並將 Oxide IME 加入目前使用者的 Windows 鍵盤清單。重新開啟要輸入的程式，按 Win+Space 選 Oxide IME。

[Code]
const
  ClassRoot = 'SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}';
  ClassKey = ClassRoot + '\InprocServer32';
  RunKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Run';
  UninstallKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{4F7BC212-59FE-424E-80CF-B13713B28EDA}_is1';
  RuntimeGateName = 'Global\OxideIme.Installing';
  LastBinary = 4;
  TermesUrl = 'https://mirrors.mit.edu/CTAN/fonts/tex-gyre/opentype/texgyretermes-regular.otf';
  TermesHash = 'cc3fe7c707b81428d23d54df3eadd9228a2bf6a4d43125d94df56f5f63134659';
  KaiUrl = 'https://data.cns11643.gov.tw/opendata/Fonts_Kai.zip';
  KaiHash = 'c602f1518f496252184ffd38f3cc8dc0a2d50fef4815e9340edda71dd501920f';
  NotoFamily = 'Noto Color Emoji';
  NotoDownloadBase = 'https://raw.githubusercontent.com/googlefonts/noto-emoji/e20cbc2bbec1926686be9f9bee7d1d2cfa1fea0e/2D/fonts/';
  NotoVectorFile = 'Noto-COLRv1.ttf';
  NotoBitmapFile = 'NotoColorEmoji_WindowsCompatible.ttf';
  NotoVectorHash = 'b8e25ea68db82f9e4d0aee921f4420be2be39887bd5c893a2ad98710531f9d0c';
  NotoBitmapHash = '2c7ede2f5438f9c1da098778bd681535933a345334008bb03fc51119f6b1cd72';
  DeferredInitializationText = '已登錄 Oxide IME。請以平常使用輸入法的帳戶登出後再登入。系統會按該帳戶原有設定或首次使用的預設值初始化資料。';
  ProfileEnableErrorText = '未能完成 Windows 輸入法語言設定。可到 Windows 繁體中文語言選項確認 Oxide IME。';

type
  TBinaryFile = record
    Name, PackageHash, OriginalHash: String;
    RetireImage: Boolean;
  end;

var
  UpdatesPage, FontsPage, DataPage, LanguagePage: TInputOptionWizardPage;
  LocationPage: TInputDirWizardPage;
  DownloadPage: TOutputProgressWizardPage;
  Keys: TArrayOfString;
  TermesIndex, KaiIndex, NotoIndex: Integer;
  TermesReady, KaiReady, NotoReady: Boolean;
  InstallError, BackupDir, CustomDirectory, PreviousMaintenance, KaiFileHash: String;
  BackupAttempt: Integer;
  InstallGate: THandle;
  Binaries: array[0..LastBinary] of TBinaryFile;
  Upgrade, RestartForCleanup, ExistingRelease, DeferredInitialization, ProfileEnableFailed: Boolean;
  BinaryInstallStarted, BinaryInstallCommitted, RuntimeStopped: Boolean;
  LegacyAborted: Boolean;
  UseNotoVector: Boolean;
  RemoveUserData, RemoveFonts: Boolean;

function MoveFileEx(const ExistingFile, NewFile: String; Flags: Cardinal): Boolean;
  external 'MoveFileExW@kernel32.dll stdcall';

function GetFileAttributes(const Path: String): Cardinal;
  external 'GetFileAttributesW@kernel32.dll stdcall';

function CreateInstallMutex(Attributes: NativeUInt; InitialOwner: Integer; const Name: String): THandle;
  external 'CreateMutexW@kernel32.dll stdcall';

function CloseInstallMutex(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

procedure EndRuntimeOperation;
begin
  if InstallGate <> 0 then begin
    CloseInstallMutex(InstallGate);
    InstallGate := 0;
  end;
end;

procedure BeginRuntimeOperation;
begin
  InstallGate := CreateInstallMutex(0, 0, RuntimeGateName);
  if InstallGate = 0 then
    RaiseException('無法鎖定 Oxide IME 安裝作業。');
  if DLLGetLastError = 183 then begin
    EndRuntimeOperation;
    RaiseException('另一個 Oxide IME 安裝或解除安裝程序正在執行。');
  end;
end;

function ReleaseNumber(const Release: String): Int64;
var
  I, Dots: Integer;
begin
  Result := 0;
  if (Length(Release) < 4) or (Release[1] <> 'v') then exit;
  Dots := 0;
  for I := 2 to Length(Release) do
    if Release[I] = '.' then begin
      if (I = 2) or (Release[I-1] = '.') or (I = Length(Release)) then exit;
      Dots := Dots + 1;
    end else if (Release[I] < '0') or (Release[I] > '9') then exit;
  if (Dots < 1) or (Dots > 2) or (Release[2] = '0') then exit;
  if not StrToVersion(Copy(Release, 2, Length(Release)), Result) then Result := 0;
end;

function InstalledRelease: String;
begin
  Result := '';
  if not RegKeyExists(HKLM64, UninstallKey) then exit;
  if not RegQueryStringValue(HKLM64, UninstallKey, 'DisplayVersion', Result) then
    RaiseException('無法讀取已安裝的 Oxide IME 版本，已停止安裝。');
  if ReleaseNumber(Result) = 0 then RaiseException('無法辨認已安裝的 Oxide IME 版本，已停止安裝。');
end;

function NeedsFullUninstall(const Release: String): Boolean;
begin
  Result := (Release <> '') and
    (ComparePackedVersion(ReleaseNumber(Release), PackVersionComponents(3, 0, 0, 0)) < 0);
end;

function HasTermes: Boolean;
begin
  Result := FontExists('TeX Gyre Termes') or FontExists('TeXGyreTermes');
end;

function HasKai: Boolean;
begin
  Result := FontExists('TW-Kai') or FontExists('全字庫正楷體');
end;

procedure InitializeWizard;
var
  I: Integer;
  OldPath, Language: String;
  FullUninstall: Boolean;
begin
  Binaries[0].Name := '{#DLL}';
  Binaries[0].PackageHash := '{#DLLHash}';
  Binaries[1].Name := '{#DLLx86}';
  Binaries[1].PackageHash := '{#DLLx86Hash}';
  Binaries[2].Name := '{#Broker}';
  Binaries[2].PackageHash := '{#BrokerHash}';
  Binaries[3].Name := '{#Maintenance}';
  Binaries[3].PackageHash := '{#MaintenanceHash}';
  Binaries[4].Name := '{#Model}';
  Binaries[4].PackageHash := '{#ModelHash}';
  FullUninstall := NeedsFullUninstall(InstalledRelease);
  Upgrade := RegQueryStringValue(HKLM64, ClassKey, '', OldPath) and
    (CompareText(ExtractFileDir(OldPath), ExpandConstant('{autopf}\OxideIME\bin')) = 0) and
    not FullUninstall;
  DataPage := CreateInputOptionPage(wpWelcome, '使用者資料目錄',
    '是否自訂使用者資料目錄？',
    '預設資料目錄為 %LOCALAPPDATA%\OxideIME，其中包含圖示、教學圖、字庫及設定。',
    True, False);
  DataPage.Add('否，使用預設目錄');
  DataPage.Add('是，選擇其他資料夾');
  DataPage.Values[0] := True;
  LocationPage := CreateInputDirPage(DataPage.ID, '選擇資料目錄',
    '請選擇 Oxide IME 使用者資料嘅儲存位置。',
    '選擇一個現有資料夾，或使用「瀏覽」建立資料夾。',
    False, '');
  LocationPage.Add('');
  LanguagePage := CreateInputOptionPage(LocationPage.ID, 'Windows 輸入法語言',
    '選擇 Oxide IME 在 Windows 鍵盤清單中所屬的語言。',
    '請選擇與 Windows 首選語言相符的項目。',
    True, False);
  LanguagePage.Add('中文（繁體，香港）');
  LanguagePage.Add('中文（繁體，台灣）');
  Language := 'hk';
  if Upgrade then
    if not RegQueryStringValue(HKLM64, ClassRoot, 'InputLanguage', Language) then
      Language := 'tw';
  if Language = 'hk' then LanguagePage.SelectedValueIndex := 0
  else LanguagePage.SelectedValueIndex := 1;
  Language := Lowercase(ExpandConstant('{param:INPUTLANGUAGE|}'));
  if Language = 'hk' then LanguagePage.SelectedValueIndex := 0
  else if Language = 'tw' then LanguagePage.SelectedValueIndex := 1
  else if Language <> '' then RaiseException('Windows 輸入法語言必須為 hk 或 tw。');

  SetArrayLength(Keys, 6);
  Keys[0] := 'cangjie';
  Keys[1] := 'stroke';
  Keys[2] := 'jyutping';
  Keys[3] := 'opencc';
  Keys[4] := 's2t';
  Keys[5] := 'ranking';
  UpdatesPage := CreateInputOptionPage(LanguagePage.ID, '公用資料更新',
    '選擇要自動更新的資料',
    '取消勾選的項目會保留現有版本。自訂詞庫由使用者自行管理。',
    False, False);
  UpdatesPage.Add('Cangjie3-Plus 公用倉頡字庫');
  UpdatesPage.Add('筆劃字庫');
  UpdatesPage.Add('Rime Cantonese 粵拼及 CanCLID 讀音');
  UpdatesPage.Add('OpenCC 繁轉簡字詞表');
  UpdatesPage.Add('OpenCC／同文堂 簡轉繁詞組表');
  UpdatesPage.Add('香港常用字及字頻');
  for I := 0 to GetArrayLength(Keys) - 1 do
    UpdatesPage.Values[I] := Keys[I] <> 'ranking';

  FontsPage := CreateInputOptionPage(UpdatesPage.ID, '選用字型',
    '按需要下載並安裝缺少的字型',
    '完整卸載舊版後會重新檢查字型，只下載已勾選且缺少的字型。略過時使用 Windows 後備字型。',
    False, False);
  TermesIndex := -1;
  KaiIndex := -1;
  NotoIndex := -1;
  if FullUninstall or not HasTermes then
    TermesIndex := FontsPage.Add('TeX Gyre Termes（CTAN）');
  if FullUninstall or not HasKai then
    KaiIndex := FontsPage.Add('TW-Kai 全字庫正楷體（數位發展部）');
  if FullUninstall or not FontExists(NotoFamily) then
    NotoIndex := FontsPage.Add(NotoFamily + '（Google Fonts，彩色 Emoji 及旗幟）');
  DownloadPage := CreateOutputProgressPage('下載字型', '正在從官方來源下載選用字型');
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := ((PageID = FontsPage.ID) and (TermesIndex = -1) and (KaiIndex = -1) and (NotoIndex = -1)) or
    ((PageID = LocationPage.ID) and (Upgrade or DataPage.Values[0])) or
    (Upgrade and ((PageID = DataPage.ID) or (PageID = UpdatesPage.ID)));
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Folder: String;
begin
  Result := True;
  if (CurPageID = DataPage.ID) and DataPage.Values[0] then
    CustomDirectory := '';
  if CurPageID <> LocationPage.ID then exit;
  Folder := Trim(LocationPage.Values[0]);
  if (Folder = '') or not DirExists(Folder) then begin
    SuppressibleMsgBox('請先選擇現有嘅資料夾。', mbError, MB_OK, IDOK);
    Result := False;
    exit;
  end;
  CustomDirectory := ExpandFileName(Folder);
end;

function NotoFontFile: String;
begin
  if UseNotoVector then
    Result := NotoVectorFile
  else
    Result := NotoBitmapFile;
end;

function NotoFontHash: String;
begin
  if NotoFontFile = NotoVectorFile then Result := NotoVectorHash
  else Result := NotoBitmapHash;
end;

function DownloadProgress(const Url, FileName: String; const Progress, Total: Int64): Boolean;
begin
  DownloadPage.SetProgress(Progress div 1024, Total div 1024);
  Result := True;
end;

function DownloadFont(const Name, Publisher, Url, FileName, Hash: String): Boolean;
begin
  Result := False;
  DownloadPage.SetText(Name, Publisher);
  DownloadPage.Show;
  try
    try
      DownloadTemporaryFile(Url, FileName, Hash, @DownloadProgress);
      Result := True;
    except
      Log(GetExceptionMessage);
      SuppressibleMsgBox(Name + ' 暫時下載不到。安裝會繼續並使用後備字型。',
        mbInformation, MB_OK, IDOK);
    end;
  finally
    DownloadPage.Hide;
  end;
end;

procedure RequestFonts(const MaintenanceExe: String);
var
  FontPath: String;
  Code: Integer;
  Output: TExecOutput;
begin
  TermesReady := False;
  KaiReady := False;
  NotoReady := False;
  KaiFileHash := '';
  if TermesIndex >= 0 then
    if FontsPage.Values[TermesIndex] and not HasTermes then
      TermesReady := DownloadFont('TeX Gyre Termes', 'CTAN', TermesUrl, 'texgyretermes-regular.otf', TermesHash);
  if KaiIndex >= 0 then
    if FontsPage.Values[KaiIndex] and not HasKai then begin
      DownloadPage.SetText('TW-Kai 全字庫正楷體', '數位發展部');
      DownloadPage.Show;
      try
        try
          DownloadTemporaryFile(KaiUrl, 'Fonts_Kai.zip', KaiHash, @DownloadProgress);
          ForceDirectories(ExpandConstant('{tmp}\kai'));
          ExtractArchive(ExpandConstant('{tmp}\Fonts_Kai.zip'), ExpandConstant('{tmp}\kai'), '', False, nil);
          FontPath := ExpandConstant('{tmp}\kai\TW-Kai.ttf');
          if not FileExists(FontPath) then
            FontPath := ExpandConstant('{tmp}\kai\TW-Kai-98_1.ttf');
          if not CopyFile(FontPath, ExpandConstant('{tmp}\TW-Kai.ttf'), True) then
            RaiseException('找不到全字庫正楷主字型。');
          KaiFileHash := GetSHA256OfFile(ExpandConstant('{tmp}\TW-Kai.ttf'));
          KaiReady := True;
        except
          Log(GetExceptionMessage);
          SuppressibleMsgBox('全字庫正楷體暫時下載不到。安裝會繼續並使用後備字型。',
            mbInformation, MB_OK, IDOK);
        end;
      finally
        DownloadPage.Hide;
      end;
    end;
  if NotoIndex >= 0 then
    if FontsPage.Values[NotoIndex] and not FontExists(NotoFamily) then begin
      UseNotoVector := False;
      if ExecAndCaptureOutputWithNativeSysDir(MaintenanceExe, '--probe-colrv1',
        ExtractFileDir(MaintenanceExe), SW_HIDE, ewWaitUntilTerminated, Code, Output) then
        if (Code = 0) and (GetArrayLength(Output.StdOut) = 1) then
          UseNotoVector := Output.StdOut[0] = 'OXIDE_IME_COLRV1';
      Log('Noto Emoji download: ' + NotoFontFile);
      NotoReady := DownloadFont(NotoFamily, 'Google Fonts', NotoDownloadBase + NotoFontFile, NotoFontFile, NotoFontHash);
    end;
end;

function SelectedUpdates: String;
var
  I: Integer;
begin
  Result := '';
  for I := 0 to GetArrayLength(Keys) - 1 do
    if UpdatesPage.Values[I] then begin
      if Result <> '' then Result := Result + ',';
      Result := Result + Keys[I];
    end;
  if Result = '' then Result := '-';
end;

function SelectedLanguage: String;
begin
  if LanguagePage.SelectedValueIndex = 1 then Result := 'tw'
  else Result := 'hk';
end;

function QuotedDirectory(const Directory: String): String;
begin
  Result := Directory;
  if (Length(Result) > 0) and (Result[Length(Result)] = '\') then
    Result := Result + '\';
  Result := '"' + Result + '"';
end;

procedure ManageInstall(const Exe, Arguments: String);
var
  Code, I: Integer;
  Output: TExecOutput;
  ErrorText: String;
begin
  if not ExecAndCaptureOutputWithNativeSysDir(Exe, Arguments,
    ExtractFileDir(Exe), SW_HIDE, ewWaitUntilTerminated, Code, Output) then
    RaiseException(Format('無法啟動輸入法安裝工具（%d）。%s', [Code, SysErrorMessage(Code)]));
  for I := 0 to GetArrayLength(Output.StdOut) - 1 do begin
    Log(Output.StdOut[I]);
    if Output.StdOut[I] = 'OXIDE_IME_RESTART_REQUIRED' then RestartForCleanup := True;
  end;
  ErrorText := '';
  for I := 0 to GetArrayLength(Output.StdErr) - 1 do begin
    Log(Output.StdErr[I]);
    if ErrorText = '' then ErrorText := Output.StdErr[I];
  end;
  if Code <> 0 then
    RaiseException('輸入法安裝操作未完成。' + #13#10 + ErrorText);
end;

procedure InstallDownloadedFont(const Exe, Name, FileName, Hash: String);
begin
  try
    ManageInstall(Exe, '--install-font ' + QuotedDirectory(ExpandConstant('{tmp}\') + FileName) + ' ' + Hash);
  except
    Log(GetExceptionMessage);
    SuppressibleMsgBox(Name + ' 未能安裝，會使用後備字體。', mbInformation, MB_OK, IDOK);
  end;
end;

procedure StartSession(const Exe: String);
var
  Code: Integer;
begin
  if Exe = '' then exit;
  try
    if not ExecAsOriginalUser(Exe, '--session', ExpandConstant('{app}'), SW_HIDE, ewNoWait, Code) then
      Log('未能啟動 Oxide IME 登入工作。');
  except
    Log(GetExceptionMessage);
  end;
end;

procedure ResumePreviousSession;
begin
  EndRuntimeOperation;
  if RuntimeStopped then begin
    RuntimeStopped := False;
    StartSession(PreviousMaintenance);
  end;
end;

procedure ClearStagedAssets;
var
  Folder: String;
begin
  Folder := ExpandConstant('{app}\.setup-assets\');
  DeleteFile(Folder + 'oxide-ime.png');
  DeleteFile(Folder + '通用操作.png');
  DeleteFile(Folder + '倉頡／速成操作.png');
  DeleteFile(Folder + '筆劃操作.png');
  DeleteFile(Folder + '粵拼操作.png');
  RemoveDir(RemoveBackslash(Folder));
end;

function BinaryHash(const Path: String): String;
var
  Found: TFindRec;
begin
  Result := '';
  if not FindFirst(Path, Found) then exit;
  try
    if (Found.Attributes and ($400 or $10)) <> 0 then
      RaiseException('程式檔案含有重新解析點或類型不符。' + Path);
    Result := GetSHA256OfFile(Path);
  finally
    FindClose(Found);
  end;
end;

function CopyBinary(Index: Integer): Boolean;
begin
  Result := not ExistingRelease or
    (CompareText(Binaries[Index].PackageHash, Binaries[Index].OriginalHash) <> 0);
end;

procedure ClearBackups;
var
  I: Integer;
  Loaded: String;
  Scheduled: Boolean;
begin
  if BackupDir = '' then exit;
  Scheduled := False;
  for I := 0 to LastBinary do begin
    if FileExists(BackupDir + '\' + Binaries[I].Name) then
      DeleteFile(BackupDir + '\' + Binaries[I].Name);
    Loaded := BackupDir + '\' + Binaries[I].Name + '.mapped';
    if FileExists(Loaded) and not DeleteFile(Loaded) then
      try
        RestartReplace(Loaded, '');
        Scheduled := True;
        RestartForCleanup := True;
      except
        Log(GetExceptionMessage);
      end;
  end;
  if not RemoveDir(BackupDir) then begin
    if Scheduled then begin
      try
        RestartReplace(BackupDir, '');
      except
        Log(GetExceptionMessage);
      end;
    end else Log('無法移除 Oxide IME 備份目錄 ' + BackupDir);
  end;
  BackupDir := '';
end;

procedure PrepareBinaries(const BinDir: String);
var
  I: Integer;
  Path, Staging: String;
  CheckWrite: TFileStream;
begin
  ClearBackups;
  for I := 0 to LastBinary do begin
    Path := BinDir + '\' + Binaries[I].Name;
    Binaries[I].OriginalHash := BinaryHash(Path);
    Binaries[I].RetireImage := False;
    if (Binaries[I].OriginalHash <> '') and CopyBinary(I) then begin
      try
        CheckWrite := TFileStream.Create(Path, fmOpenReadWrite or fmShareExclusive);
        CheckWrite.Free;
      except
        if CompareText(ExtractFileExt(Path), '.dll') <> 0 then
          RaiseException('程式檔案仍在使用或無法替換。請關閉使用 Oxide IME 的程式，或重新開機後重試。' + #13#10 + Path);
        Binaries[I].RetireImage := True;
      end;
    end;
  end;
  for I := 0 to LastBinary do
    if (Binaries[I].OriginalHash <> '') and CopyBinary(I) then begin
      if BackupDir = '' then begin
        BackupAttempt := BackupAttempt + 1;
        Staging := BinDir + '\.oxide-restore-' + ExtractFileName(ExpandConstant('{tmp}')) + '-' + IntToStr(BackupAttempt);
        if not CreateDir(Staging) then
          RaiseException('無法建立既有程式的備份目錄。' + Staging);
        BackupDir := Staging;
      end;
      Path := BinDir + '\' + Binaries[I].Name;
      Staging := BackupDir + '\' + Binaries[I].Name;
      if not CopyFile(Path, Staging, True) or
        (CompareText(BinaryHash(Staging), Binaries[I].OriginalHash) <> 0) then
        RaiseException('無法備份既有程式檔案。' + Path);
    end;
  for I := 0 to LastBinary do
    if Binaries[I].RetireImage then begin
      Path := BinDir + '\' + Binaries[I].Name;
      Staging := BackupDir + '\' + Binaries[I].Name + '.mapped';
      { 已映射的 DLL 仍供原宿主使用，讓新宿主從正式路徑載入新版。 }
      if not MoveFileEx(Path, Staging, $8) then
        RaiseException('DLL 仍在使用且無法移動。請關閉使用 Oxide IME 的程式，或重新開機後重試。' + #13#10 + Path);
      BinaryInstallStarted := True;
      Log('已保留宿主使用中的舊 DLL ' + Staging);
    end;
end;

function RestoreBinaries: String;
var
  I: Integer;
  Path, SavedFile: String;
begin
  Result := '';
  for I := 0 to LastBinary do
    if CopyBinary(I) then begin
      Path := ExpandConstant('{app}\bin\') + Binaries[I].Name;
      try
        if Binaries[I].OriginalHash = '' then begin
          if FileExists(Path) and not DeleteFile(Path) then
            RaiseException('無法刪除未提交的程式檔案。' + Path);
        end else if CompareText(BinaryHash(Path), Binaries[I].OriginalHash) <> 0 then begin
          SavedFile := BackupDir + '\' + Binaries[I].Name;
          if CompareText(BinaryHash(SavedFile), Binaries[I].OriginalHash) <> 0 then
            RaiseException('程式備份無法驗證。' + SavedFile);
          { MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH。備份與目的地位於同一磁碟。 }
          if not MoveFileEx(SavedFile, Path, $9) then
            RaiseException('無法還原程式檔案。' + Path);
        end;
      except
        Result := Result + #13#10 + GetExceptionMessage;
      end;
    end;
  if Result = '' then begin
    BinaryInstallStarted := False;
    ClearBackups;
  end else if BackupDir <> '' then
    Result := Result + #13#10 + '程式備份保留於 ' + BackupDir;
end;

function LegacyFilesRemain(const AppDir: String): Boolean;
var
  Found: TFindRec;
  Attr, ErrorCode: Cardinal;
begin
  Result := True;
  Attr := GetFileAttributes(AppDir);
  if Attr = $FFFFFFFF then begin
    ErrorCode := DLLGetLastError;
    Result := (ErrorCode <> 2) and (ErrorCode <> 3);
    exit;
  end;
  if (Attr and $410) <> $10 then exit;
  if not FindFirst(AppDir + '\*', Found) then exit;
  try
    repeat
      if (Found.Name <> '.') and (Found.Name <> '..') then begin
        { v1.0 和 v1.1 可留下空目錄。不可跟隨重新解析點。 }
        if ((Found.Attributes and $410) <> $10) or
          ((CompareText(Found.Name, 'bin') <> 0) and (CompareText(Found.Name, 'licenses') <> 0)) or
          not RemoveDir(AppDir + '\' + Found.Name) then exit;
      end;
    until not FindNext(Found);
    Result := False;
  finally
    FindClose(Found);
  end;
end;

function LegacyDllMessage(const AppDir: String): String;
var
  Found: TFindRec;
  Names: String;
begin
  Result := '';
  if (GetFileAttributes(AppDir + '\bin') and $410) <> $10 then exit;
  if not FindFirst(AppDir + '\bin\oxide_ime*.dll', Found) then exit;
  try
    repeat
      if (Found.Attributes and $410) = 0 then begin
        if Names <> '' then Names := Names + '、';
        Names := Names + Found.Name;
      end;
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
  if Names <> '' then
    Result := '舊版 Oxide IME 的 DLL 尚未移除：' + Names + '。已停止安裝。' + #13#10 +
      '這些檔案可能仍由其他程式使用。請重新啟動 Windows，再次執行 {#Release} 安裝程式。' + #13#10 +
      '若重啟後仍出現此提示，請先完成舊版清理，再試安裝。';
end;

procedure RemoveLegacy(const AppDir, Tool, Release: String);
var
  Uninstaller, InstalledTool, Value, Args, DllMessage: String;
  Code, I: Integer;
  Early: Boolean;
begin
  { 中途失敗後即使舊登錄已消失，也不可返回上一步再當作全新安裝。 }
  LegacyAborted := True;
  Uninstaller := AppDir + '\unins000.exe';
  InstalledTool := AppDir + '\bin\oxide_ime_maintenance_' + Release + '.exe';
  if not RegQueryStringValue(HKLM64, UninstallKey, 'Inno Setup: App Path', Value) or
    (CompareText(Value, AppDir) <> 0) or
    not RegQueryStringValue(HKLM64, UninstallKey, 'UninstallString', Value) or
    (CompareText(Value, '"' + Uninstaller + '"') <> 0) or
    ((GetFileAttributes(AppDir) and $410) <> $10) or
    ((GetFileAttributes(AppDir + '\bin') and $410) <> $10) or
    (BinaryHash(Uninstaller) = '') or (BinaryHash(AppDir + '\unins000.dat') = '') or
    (BinaryHash(InstalledTool) = '') then
    RaiseException('舊版 Oxide IME 的卸載資料不完整或路徑不符，已停止安裝。');

  if WizardSilent then RaiseException('需要互動確認才能完整卸載舊版 Oxide IME。');
  if MsgBox('偵測到 Oxide IME ' + Release + '，與 {#Release} 不相容。' + #13#10#13#10 +
    '繼續將先完整卸載舊版，啟用全部清理選項，永久刪除目前桌面帳戶的所有 Oxide IME 資料，' +
    '包括自訂字典、設定、dictionaries\build、圖像和日誌，並移除有安裝紀錄且未被替換的字體。' + #13#10#13#10 +
    '請先備份需要保留的資料。是否完整卸載舊版並繼續安裝？',
    mbConfirmation, MB_YESNOCANCEL or MB_DEFBUTTON2) <> IDYES then
    RaiseException('已取消安裝，未卸載舊版。');

  Early := ComparePackedVersion(ReleaseNumber(Release), PackVersionComponents(1, 2, 0, 0)) < 0;
  BeginRuntimeOperation;
  try
    { 舊版即使資料清理失敗也會刪除 DataDirectory。先用原帳戶清理並核實，以免遺失路徑。 }
    ManageInstall(Tool, '--cleanup-legacy-data');
    { 舊 Inno 靜默卸載會保留資料並吞掉清理錯誤，先直接執行其 Maintenance 並核對退出碼。 }
    Args := '--unregister';
    if not Early then Args := Args + ' --remove-user-data --remove-fonts';
    ManageInstall(InstalledTool, Args);
  finally
    { 舊卸載程式要自行取得同一把鎖。 }
    EndRuntimeOperation;
  end;

  if not ExecWithNativeSysDir(Uninstaller, '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART',
    ExpandConstant('{tmp}'), SW_HIDE, ewWaitUntilTerminated, Code) then
    RaiseException(Format('無法啟動舊版 Oxide IME 卸載程式（錯誤碼 %d），已停止安裝。', [Code]));
  if Code <> 0 then begin
    DllMessage := LegacyDllMessage(AppDir);
    if DllMessage <> '' then DllMessage := #13#10 + DllMessage;
    RaiseException(Format('舊版 Oxide IME 卸載程式未成功完成（退出碼 %d），已停止安裝。', [Code]) +
      DllMessage);
  end;
  { Inno 的暫存副本在原程序退出後才會刪除 unins000.exe 並釋放鎖。 }
  for I := 1 to 100 do begin
    if not FileExists(Uninstaller) and not CheckForMutexes(RuntimeGateName) then break;
    Sleep(100);
  end;
  DllMessage := LegacyDllMessage(AppDir);
  if DllMessage <> '' then RaiseException(DllMessage);
  if CheckForMutexes(RuntimeGateName) then
    RaiseException('舊版 Oxide IME 仍有程序未結束，已停止安裝。請退出相關程序後再試。');
  if RegKeyExists(HKLM64, UninstallKey) then
    RaiseException('舊版 Oxide IME 的卸載登錄仍未清除，已停止安裝。請先完成舊版卸載。');
  if RegKeyExists(HKLM64, ClassKey) or RegKeyExists(HKLM32, ClassKey) then
    RaiseException('舊版 Oxide IME 的輸入法登錄仍未清除，已停止安裝。請先完成舊版卸載。');
  if RegQueryStringValue(HKLM64, RunKey, 'OxideIme', Value) then
    RaiseException('舊版 Oxide IME 的登入啟動項目仍未清除，已停止安裝。請先完成舊版卸載。');
  if LegacyFilesRemain(AppDir) then
    RaiseException('舊版 Oxide IME 的程式目錄仍有殘留，或無法確認已清除。已停止安裝，請先完成舊版卸載。');
  ExistingRelease := False;
  PreviousMaintenance := '';
  LegacyAborted := False;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  AppDir, BinDir, Path, Installed: String;
  EndQuote: Integer;
  Found: TFindRec;
begin
  Result := '';
  if LegacyAborted then begin
    Result := '舊版卸載已取消或未完成。請退出安裝程式。';
    exit;
  end;
  if BinaryInstallStarted and not BinaryInstallCommitted then begin
    Result := RestoreBinaries;
    if Result <> '' then exit;
  end;
  ExistingRelease := False;
  PreviousMaintenance := '';
  AppDir := ExpandConstant('{app}');
  BinDir := AppDir + '\bin';
  if CompareText(AppDir, ExpandConstant('{autopf}\OxideIME')) <> 0 then begin
    Result := '請使用 Program Files 下的 OxideIME 安裝目錄。';
    exit;
  end;
  try
    Installed := InstalledRelease;
  except
    Result := GetExceptionMessage;
    exit;
  end;
  if Installed = '' then begin
    Result := LegacyDllMessage(AppDir);
    if Result <> '' then exit;
  end;
  if (Installed = '') and (FileExists(AppDir + '\unins000.dat') or FileExists(AppDir + '\unins000.exe')) then begin
    Result := '找不到原有 Oxide IME 的卸載登錄，已停止安裝。';
    exit;
  end;
  if (Installed = '') and FindFirst(BinDir + '\oxide_ime_*', Found) then begin
    FindClose(Found);
    Result := 'Oxide IME 的舊程式檔案仍未清除，請確認卸載完成後再試。';
    exit;
  end;
  if RegQueryStringValue(HKLM64, ClassKey, '', Path) then begin
    if (Installed = '') or (CompareText(Path, BinDir + '\oxide_ime_' + Installed + '.dll') <> 0) then begin
      Result := 'Windows 已登記另一套 Oxide IME。請先移除該安裝或解除登錄。';
      exit;
    end;
    ExistingRelease := CompareText(ExtractFileName(Path), '{#DLL}') = 0;
  end;
  if RegQueryStringValue(HKLM32, ClassKey, '', Path) then begin
    if (Installed = '') or (CompareText(Path, BinDir + '\oxide_ime_' + Installed + '_x86.dll') <> 0) then begin
      Result := 'Windows 已登記另一套 32 位元 Oxide IME。請先移除該安裝或解除登錄。';
      exit;
    end;
    ExistingRelease := ExistingRelease or (CompareText(ExtractFileName(Path), '{#DLLx86}') = 0);
  end;
  if FindFirst(AppDir, Found) then
    try
      if (Found.Attributes and ($400 or $10)) <> $10 then begin
        Result := '正式安裝目錄含有重新解析點或路徑類型不符。';
        exit;
      end;
    finally
      FindClose(Found);
    end;
  if FindFirst(AppDir + '\*', Found) then
    try
      repeat
        if (Found.Name <> '.') and (Found.Name <> '..') then
          if (Found.Attributes and $400 <> 0) or
            ((CompareText(Found.Name, 'bin') <> 0) and (CompareText(Found.Name, 'licenses') <> 0) and
             (CompareText(Found.Name, 'templates') <> 0) and (CompareText(Found.Name, '.setup-assets') <> 0) and
             (CompareText(Found.Name, 'unins000.exe') <> 0) and (CompareText(Found.Name, 'unins000.dat') <> 0)) then begin
            Result := '正式安裝目錄含有其他檔案。請先移除原有安裝或整理該目錄。';
            exit;
          end;
      until not FindNext(Found);
    finally
      FindClose(Found);
    end;
  if RegQueryStringValue(HKLM64, RunKey, 'OxideIme', Path) then begin
    if Copy(Path, 1, 1) = '"' then Path := Copy(Path, 2, Length(Path) - 1) else Path := '';
    EndQuote := Pos('"', Path);
    PreviousMaintenance := Copy(Path, 1, EndQuote - 1);
    if (Installed = '') or
      (CompareText(PreviousMaintenance, BinDir + '\oxide_ime_maintenance_' + Installed + '.exe') <> 0) or
      (Copy(Path, EndQuote, Length(Path)) <> '" --session') then begin
      Result := '同名登入啟動項目由其他程式持有。';
      exit;
    end;
    ExistingRelease := ExistingRelease or (CompareText(ExtractFileName(PreviousMaintenance), '{#Maintenance}') = 0);
  end;
  try
    Path := ExpandConstant('{tmp}\{#Maintenance}');
    if not FileExists(Path) then ExtractTemporaryFile('{#Maintenance}');
    if CompareText(BinaryHash(Path), Binaries[3].PackageHash) <> 0 then
      RaiseException('安裝準備工具無法驗證。');
    if NeedsFullUninstall(Installed) then RemoveLegacy(AppDir, Path, Installed);
    if not WizardSilent then RequestFonts(Path);
    BeginRuntimeOperation;
    RuntimeStopped := True;
    ManageInstall(Path, '--prepare-install');
    PrepareBinaries(BinDir);
  except
    Result := GetExceptionMessage;
    if BinaryInstallStarted then Result := Result + RestoreBinaries
    else ClearBackups;
    ResumePreviousSession;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code, I: Integer;
  Exe, InitArgs, Path: String;
begin
  if CurStep = ssInstall then BinaryInstallStarted := True;
  if CurStep = ssPostInstall then begin
    Exe := ExpandConstant('{app}\bin\{#Maintenance}');
    try
      for I := 0 to LastBinary do begin
        Path := ExpandConstant('{app}\bin\') + Binaries[I].Name;
        if CompareText(BinaryHash(Path), Binaries[I].PackageHash) <> 0 then
          RaiseException('安裝檔案不完整，未提交新版本的登錄。' + Path);
      end;
      Log('Oxide IME Windows input language: ' + SelectedLanguage);
      ManageInstall(Exe, '--register "' + ExpandConstant('{tmp}\oxide-seed') + '" {#TemplatesHash}');
    except
      InstallError := GetExceptionMessage;
      InstallError := InstallError + RestoreBinaries;
      ClearStagedAssets;
      ResumePreviousSession;
      SuppressibleMsgBox(InstallError, mbError, MB_OK, IDOK);
      exit;
    end;
    BinaryInstallCommitted := True;
    ClearBackups;
    if TermesReady and not HasTermes then
      InstallDownloadedFont(Exe, 'TeX Gyre Termes', 'texgyretermes-regular.otf', TermesHash);
    if KaiReady and not HasKai then
      InstallDownloadedFont(Exe, 'TW-Kai 全字庫正楷體', 'TW-Kai.ttf', KaiFileHash);
    if NotoReady and not FontExists(NotoFamily) then
      InstallDownloadedFont(Exe, NotoFamily, NotoFontFile, NotoFontHash);
    InitArgs := '--initialize ' + SelectedUpdates;
    if CustomDirectory <> '' then
      InitArgs := InitArgs + ' --data-directory ' + QuotedDirectory(CustomDirectory);
    try
      DeferredInitialization :=
        not ExecAsOriginalUser(Exe, InitArgs, ExpandConstant('{app}'), SW_HIDE,
          ewWaitUntilTerminated, Code) or (Code <> 0);
    except
        DeferredInitialization := True;
      Log(GetExceptionMessage);
      end;
    if DeferredInitialization then Log(DeferredInitializationText)
    else ClearStagedAssets;
    RuntimeStopped := False;
    EndRuntimeOperation;
    try
      ProfileEnableFailed :=
        not ExecAsOriginalUser(Exe, '--enable-profile ' + SelectedLanguage, ExpandConstant('{app}'), SW_HIDE,
          ewWaitUntilTerminated, Code) or (Code <> 0);
      if ProfileEnableFailed then Log(Format('%s（%d）', [ProfileEnableErrorText, Code]))
      else if not RegWriteStringValue(HKLM64, ClassRoot, 'InputLanguage', SelectedLanguage) then begin
        ProfileEnableFailed := True;
        Log('無法儲存已啟用的 Windows 輸入法語言。');
      end;
    except
      ProfileEnableFailed := True;
      Log(GetExceptionMessage);
    end;
    if not DeferredInitialization then StartSession(Exe);
  end;
end;

procedure DeinitializeSetup;
var
  RestoreError: String;
begin
  if BinaryInstallStarted and not BinaryInstallCommitted then begin
    RestoreError := RestoreBinaries;
    if RestoreError <> '' then begin
      Log(RestoreError);
      SuppressibleMsgBox(RestoreError, mbError, MB_OK, IDOK);
    end;
  end else
    ClearBackups;
  ResumePreviousSession;
end;

function NeedRestart: Boolean;
begin
  Result := RestartForCleanup;
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if InstallError <> '' then Result := 10
  else if DeferredInitialization then Result := 11
  else if ProfileEnableFailed then Result := 12;
end;

procedure CurPageChanged(PageID: Integer);
var
  MessageText: String;
begin
  if PageID = wpFinished then begin
    MessageText := InstallError;
    if DeferredInitialization then MessageText := DeferredInitializationText;
    if ProfileEnableFailed then begin
      if MessageText <> '' then MessageText := MessageText + #13#10;
      MessageText := MessageText + ProfileEnableErrorText;
    end;
    if MessageText <> '' then WizardForm.FinishedLabel.Caption := MessageText;
  end;
end;

function UninstallCheckbox(Form: TSetupForm; const Caption, Detail: String;
  Top: Integer; Checked: Boolean): TNewCheckBox;
var
  LabelText: TNewStaticText;
begin
  Result := TNewCheckBox.Create(Form);
  Result.Parent := Form;
  Result.Caption := Caption;
  Result.SetBounds(ScaleX(18), ScaleY(Top), Form.ClientWidth - ScaleX(36), ScaleY(22));
  Result.Checked := Checked;

  LabelText := TNewStaticText.Create(Form);
  LabelText.Parent := Form;
  LabelText.AutoSize := False;
  LabelText.WordWrap := True;
  LabelText.Caption := Detail;
  LabelText.SetBounds(ScaleX(38), ScaleY(Top + 23), Form.ClientWidth - ScaleX(56), ScaleY(33));
end;

function ChooseUninstallOptions: Boolean;
var
  Form: TSetupForm;
  FontChoice, DataChoice: TNewCheckBox;
  NextButton, CancelButton: TNewButton;
  W, Y: Integer;
begin
  RemoveFonts := True;
  RemoveUserData := False;
  Result := True;
  if UninstallSilent then exit;

  Form := CreateCustomForm(390, 163, True, True);
  try
    Form.Caption := 'Oxide IME 卸載選項';
    FontChoice := UninstallCheckbox(Form, '移除由 Oxide IME 安裝的字體',
      '只會移除有安裝紀錄而且未被替換嘅字體。', 13, RemoveFonts);
    DataChoice := UninstallCheckbox(Form, '刪除目前桌面帳戶嘅使用者資料',
      '包括自訂詞庫、設定、圖像同日誌。資料目錄內嘅其他項目會保留。', 65, RemoveUserData);

    NextButton := TNewButton.Create(Form);
    NextButton.Parent := Form;
    NextButton.Caption := '繼續';
    NextButton.ModalResult := mrOk;
    NextButton.Default := True;

    CancelButton := TNewButton.Create(Form);
    CancelButton.Parent := Form;
    CancelButton.Caption := '取消';
    CancelButton.ModalResult := mrCancel;
    CancelButton.Cancel := True;

    W := Form.CalculateButtonWidth([NextButton.Caption, CancelButton.Caption]);
    Y := Form.ClientHeight - ScaleY(38);
    CancelButton.SetBounds(Form.ClientWidth - ScaleX(18) - W, Y, W, ScaleY(25));
    NextButton.SetBounds(CancelButton.Left - ScaleX(8) - W, Y, W, ScaleY(25));
    Form.ActiveControl := FontChoice;
    Form.FlipAndCenterIfNeeded(True, nil, False);
    Result := Form.ShowModal = mrOk;
    if Result then begin
      RemoveFonts := FontChoice.Checked;
      RemoveUserData := DataChoice.Checked;
    end;
  finally
    Form.Free;
  end;
end;

function IsPlainDirectory(const Path: String): Boolean;
var
  Attributes: Cardinal;
begin
  Attributes := GetFileAttributes(Path);
  { 只處理一般目錄，避免跟隨 junction 或符號連結。 }
  Result := (Attributes <> $FFFFFFFF) and ((Attributes and $410) = $10);
end;

procedure RemoveInstallDirectory(const Path: String);
begin
  if not IsPlainDirectory(Path) then exit;
  if RemoveDir(Path) then exit;
  try
    { Windows 重開機時只會刪除已清空的目錄。 }
    RestartReplace(Path, '');
    Log('已排程於重新開機後移除空目錄 ' + Path);
  except
    Log(GetExceptionMessage);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Args, AppDir: String;
begin
  if CurUninstallStep = usAppMutexCheck then begin
    { Inno 已完成卸載確認，目前尚未開始清理。 }
    if not ChooseUninstallOptions then Abort;
  end else if CurUninstallStep = usUninstall then begin
    BeginRuntimeOperation;
    Args := '--unregister';
    if RemoveUserData then Args := Args + ' --remove-user-data';
    if RemoveFonts then Args := Args + ' --remove-fonts';
    try
      ManageInstall(ExpandConstant('{app}\bin\{#Maintenance}'), Args);
    except
      Log(GetExceptionMessage);
      SuppressibleMsgBox('部分 Oxide IME 清理工作未完成。安裝檔案仍會繼續移除。' + #13#10 +
        GetExceptionMessage, mbError, MB_OK, IDOK);
    end;
  end else if CurUninstallStep = usPostUninstall then begin
    AppDir := ExpandConstant('{app}');
    if IsPlainDirectory(AppDir) then begin
      { 在檔案的重開機清理登記之後，依子目錄到父目錄的順序處理。 }
      RemoveInstallDirectory(AppDir + '\bin');
      RemoveInstallDirectory(AppDir);
    end;
  end;
end;

function UninstallNeedRestart: Boolean;
begin
  Result := not UninstallSilent;
end;

procedure DeinitializeUninstall;
begin
  EndRuntimeOperation;
end;
