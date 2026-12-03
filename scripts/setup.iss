#define AppName "Oxide IME"
#define DLL "oxide_ime_" + Release + ".dll"
#define DLLx86 "oxide_ime_" + Release + "_x86.dll"
#define Broker "oxide_ime_broker_" + Release + ".exe"
#define Maintenance "oxide_ime_maintenance_" + Release + ".exe"
#define DLLHash GetSHA256OfFile(Binaries + "\" + DLL)
#define DLLx86Hash GetSHA256OfFile(Binaries + "\" + DLLx86)
#define BrokerHash GetSHA256OfFile(Binaries + "\" + Broker)
#define MaintenanceHash GetSHA256OfFile(Binaries + "\" + Maintenance)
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
Source: "{#Licenses}\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#Assets}\templates\*"; DestDir: "{tmp}\oxide-seed"; Flags: ignoreversion recursesubdirs deleteafterinstall
Source: "{#TemplateManifest}"; DestDir: "{tmp}\oxide-seed"; DestName: ".oxide-package.json"; Flags: ignoreversion deleteafterinstall
Source: "{#Assets}\oxide-ime.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\通用操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\倉頡／速成操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\筆劃操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{#Assets}\help\粵拼操作.png"; DestDir: "{app}\.setup-assets"; Flags: ignoreversion
Source: "{tmp}\texgyretermes-regular.otf"; DestDir: "{autofonts}"; FontInstall: "TeXGyreTermes-Regular (OpenType)"; Flags: external skipifsourcedoesntexist onlyifdoesntexist uninsneveruninstall fontisnttruetype; Check: InstallTermes
Source: "{tmp}\TW-Kai.ttf"; DestDir: "{autofonts}"; FontInstall: "全字庫正楷體"; Flags: external skipifsourcedoesntexist onlyifdoesntexist uninsneveruninstall; Check: InstallKai
Source: "{tmp}\{code:NotoFontFile}"; DestDir: "{autofonts}"; FontInstall: "Noto Color Emoji"; Flags: external skipifsourcedoesntexist onlyifdoesntexist uninsneveruninstall; Check: InstallNoto

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Messages]
FinishedLabel=已完成安裝，並將 Oxide IME 加入目前使用者的 Windows 鍵盤清單。重新開啟要輸入的程式，按 Win+Space 選 Oxide IME。

[Code]
const
  ClassRoot = 'SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}';
  ClassKey = ClassRoot + '\InprocServer32';
  RunKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Run';
  RuntimeGateName = 'Global\OxideIme.Installing';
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
  InstallError, BackupDir, CustomDirectory, PreviousMaintenance: String;
  BackupAttempt: Integer;
  InstallGate: THandle;
  Binaries: array[0..3] of TBinaryFile;
  Upgrade, RestartForCleanup, ExistingRelease, DeferredInitialization, ProfileEnableFailed: Boolean;
  BinaryInstallStarted, BinaryInstallCommitted, RuntimeStopped: Boolean;

function MoveFileEx(const ExistingFile, NewFile: String; Flags: Cardinal): Boolean;
  external 'MoveFileExW@kernel32.dll stdcall';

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
begin
  Binaries[0].Name := '{#DLL}';
  Binaries[0].PackageHash := '{#DLLHash}';
  Binaries[1].Name := '{#DLLx86}';
  Binaries[1].PackageHash := '{#DLLx86Hash}';
  Binaries[2].Name := '{#Broker}';
  Binaries[2].PackageHash := '{#BrokerHash}';
  Binaries[3].Name := '{#Maintenance}';
  Binaries[3].PackageHash := '{#MaintenanceHash}';
  Upgrade := RegQueryStringValue(HKLM64, ClassKey, '', OldPath) and
    (CompareText(ExtractFileDir(OldPath), ExpandConstant('{autopf}\OxideIME\bin')) = 0);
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
    '略過時會使用 Windows 後備字型。',
    False, False);
  TermesIndex := -1;
  KaiIndex := -1;
  NotoIndex := -1;
  if not HasTermes then
    TermesIndex := FontsPage.Add('TeX Gyre Termes（CTAN）');
  if not HasKai then
    KaiIndex := FontsPage.Add('TW-Kai 全字庫正楷體（數位發展部）');
  if not FontExists(NotoFamily) then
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

function InstallTermes: Boolean;
begin
  Result := TermesReady;
end;

function InstallKai: Boolean;
begin
  Result := KaiReady;
end;

function NotoFontFile(Param: String): String;
var
  Version: TWindowsVersion;
begin
  GetWindowsVersionEx(Version);
  if (Version.Major > 10) or ((Version.Major = 10) and (Version.Build >= 26100)) then
    Result := NotoVectorFile
  else
    Result := NotoBitmapFile;
end;

function InstallNoto: Boolean;
begin
  Result := NotoReady;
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

procedure RequestFonts;
var
  FontPath, NotoFile, NotoHash: String;
begin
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
      NotoFile := NotoFontFile('');
      if NotoFile = NotoVectorFile then NotoHash := NotoVectorHash
      else NotoHash := NotoBitmapHash;
      NotoReady := DownloadFont(NotoFamily, 'Google Fonts', NotoDownloadBase + NotoFile, NotoFile, NotoHash);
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
  for I := 0 to 3 do begin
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
  for I := 0 to 3 do begin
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
  for I := 0 to 3 do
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
  for I := 0 to 3 do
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
  for I := 0 to 3 do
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

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  AppDir, BinDir, Path: String;
  EndQuote: Integer;
  Found: TFindRec;
begin
  Result := '';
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
  if RegQueryStringValue(HKLM64, ClassKey, '', Path) then begin
    if CompareText(ExtractFileDir(Path), BinDir) <> 0 then begin
      Result := 'Windows 已登記另一套 Oxide IME。請先移除該安裝或解除登錄。';
      exit;
    end;
    ExistingRelease := CompareText(ExtractFileName(Path), '{#DLL}') = 0;
  end;
  if RegQueryStringValue(HKLM32, ClassKey, '', Path) then begin
    if CompareText(ExtractFileDir(Path), BinDir) <> 0 then begin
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
    if (CompareText(ExtractFileDir(PreviousMaintenance), BinDir) <> 0) or
      (CompareText(Copy(ExtractFileName(PreviousMaintenance), 1, 23), 'oxide_ime_maintenance_v') <> 0) or
      (Copy(Path, EndQuote, Length(Path)) <> '" --session') then begin
      Result := '同名登入啟動項目由其他程式持有。';
      exit;
    end;
    ExistingRelease := ExistingRelease or (CompareText(ExtractFileName(PreviousMaintenance), '{#Maintenance}') = 0);
  end;
  if not WizardSilent then RequestFonts;
  try
    BeginRuntimeOperation;
    Path := ExpandConstant('{tmp}\{#Maintenance}');
    if not FileExists(Path) then ExtractTemporaryFile('{#Maintenance}');
    if CompareText(BinaryHash(Path), Binaries[3].PackageHash) <> 0 then
      RaiseException('安裝準備工具無法驗證。');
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
      for I := 0 to 3 do begin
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

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Args: String;
begin
  if CurUninstallStep = usUninstall then begin
    BeginRuntimeOperation;
    Args := '--unregister';
    if not UninstallSilent then
      if SuppressibleMsgBox(
        '要一併刪除目前桌面帳戶嘅 Oxide IME 使用者資料嗎？' + #13#10 + #13#10 +
        '將刪除資料目錄內嘅 dictionaries、setting、assets、logs 同 .initialized，' +
        '包括自訂詞庫及設定。其他同層項目會保留。',
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
        Args := Args + ' --remove-user-data';
    try
      ManageInstall(ExpandConstant('{app}\bin\{#Maintenance}'), Args);
    except
      Log(GetExceptionMessage);
      SuppressibleMsgBox('部分 Oxide IME 清理工作未完成。安裝檔案仍會繼續移除。' + #13#10 +
        GetExceptionMessage, mbError, MB_OK, IDOK);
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
