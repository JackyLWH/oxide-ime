#define AppName "Oxide IME"
#define Broker ArtifactPrefix + "_broker_" + Release + ".exe"
#define PS "{sys}\WindowsPowerShell\v1.0\powershell.exe"

[Setup]
AppId={{D80BB84C-CB47-4AAB-A65D-CE3B93CD1AD3}
AppName={#AppName}
AppVersion=0.1.{#Stage}
VersionInfoVersion=0.1.{#Stage}.0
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
UninstallDisplayIcon={app}\outputs\{#ArtifactPrefix}_{#Release}.dll
WizardStyle=modern
OutputDir={#OutputFolder}
OutputBaseFilename=OxideIme-Setup-{#Release}
Compression=lzma2
SolidCompression=yes
SetupLogging=yes
ArchiveExtraction=full

[Languages]
Name: "zhTW"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"

[Files]
Source: "{#Payload}\outputs\{#ArtifactPrefix}_{#Release}.dll"; DestDir: "{app}\outputs"; Flags: onlyifdoesntexist uninsrestartdelete
Source: "{#Payload}\outputs\{#ArtifactPrefix}_{#Release}_x86.dll"; DestDir: "{app}\outputs"; Flags: onlyifdoesntexist uninsrestartdelete
Source: "{#Payload}\outputs\{#Broker}"; DestDir: "{app}\outputs"; Flags: onlyifdoesntexist uninsrestartdelete
Source: "{#Payload}\outputs\OxideIme-LoL-Recovery-{#Release}.exe"; DestDir: "{app}\outputs"; Flags: onlyifdoesntexist uninsrestartdelete
Source: "{#Payload}\scripts\*.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion
Source: "{#Payload}\assets\oxide-ime-events.man"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "{#Payload}\installer\manage.ps1"; DestDir: "{app}\installer"; Flags: ignoreversion
Source: "{#Payload}\installer\defaults\cangjie3_custom.dict.yaml"; DestDir: "{app}\installer\defaults"; Flags: ignoreversion
Source: "{#Payload}\installer\defaults\homophone.fuzzy.yaml"; DestDir: "{app}\installer\defaults"; Flags: ignoreversion
Source: "{#Payload}\installer\defaults\clipboard_s2t\custom.txt"; DestDir: "{app}\installer\defaults\clipboard_s2t"; Flags: ignoreversion
Source: "{#Payload}\installer\defaults\clipboard_s2t\standard.txt"; DestDir: "{app}\installer\defaults\clipboard_s2t"; Flags: ignoreversion
Source: "{#Payload}\release-version.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Payload}\data\cangjie3.dict.yaml"; DestDir: "{app}\data"; Flags: onlyifdoesntexist
Source: "{#Payload}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#Payload}\安裝及使用.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{tmp}\texgyretermes-regular.otf"; DestDir: "{autofonts}"; FontInstall: "TeXGyreTermes-Regular (OpenType)"; Flags: external skipifsourcedoesntexist onlyifdoesntexist uninsneveruninstall fontisnttruetype; Check: InstallTermes
Source: "{tmp}\TW-Kai.ttf"; DestDir: "{autofonts}"; FontInstall: "全字庫正楷體"; Flags: external skipifsourcedoesntexist onlyifdoesntexist uninsneveruninstall; Check: InstallKai

[UninstallDelete]
Type: files; Name: "{app}\update-policy.txt"
Type: files; Name: "{app}\update-interval.txt"
Type: files; Name: "{app}\data\opencc.json"
Type: files; Name: "{app}\data\jyutping.json"
Type: files; Name: "{app}\data\common-rank.txt"
Type: files; Name: "{app}\data\last-update.txt"
Type: files; Name: "{app}\data\.update-lock"
Type: files; Name: "{app}\data\.publish"
Type: files; Name: "{app}\data\.download"
Type: dirifempty; Name: "{app}\data"

[Messages]
FinishedLabel=已完成 Oxide IME 安裝。重新開啟要輸入的程式，按 Win+Space 選 Oxide IME。如未列出，請到 Windows 繁體中文語言選項新增鍵盤。

[Code]
const
  ClassKey = 'SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32';
  TermesUrl = 'https://mirrors.mit.edu/CTAN/fonts/tex-gyre/opentype/texgyretermes-regular.otf';
  TermesHash = 'cc3fe7c707b81428d23d54df3eadd9228a2bf6a4d43125d94df56f5f63134659';
  KaiUrl = 'https://data.cns11643.gov.tw/opendata/Fonts_Kai.zip';
  KaiHash = 'c602f1518f496252184ffd38f3cc8dc0a2d50fef4815e9340edda71dd501920f';

var
  UpdatesPage, FontsPage, DataPage: TInputOptionWizardPage;
  DownloadPage: TOutputProgressWizardPage;
  Keys: TArrayOfString;
  TermesIndex, KaiIndex: Integer;
  TermesReady, KaiReady: Boolean;
  InstallError: String;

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
  Existing: TArrayOfString;
  I, J: Integer;
begin
  DataPage := CreateInputOptionPage(wpWelcome, '使用者資料目錄',
    '選擇詞庫及模糊音設定的存放位置',
    '預設儲存於 %LOCALAPPDATA%\OxideIme\data。勾選後可另選資料夾。',
    False, False);
  DataPage.Add('選擇其他資料目錄');
  SetArrayLength(Keys, 4);
  Keys[0] := 'opencc';
  Keys[1] := 'jyutping';
  Keys[2] := 'ranking';
  Keys[3] := 'cangjie';
  UpdatesPage := CreateInputOptionPage(DataPage.ID, '公用資料更新',
    '選擇要自動更新的資料',
    '取消勾選的項目會保留現有版本。所有自訂倉頡檔案由使用者自行管理。',
    False, False);
  UpdatesPage.Add('OpenCC 繁轉簡字詞表');
  UpdatesPage.Add('Rime Cantonese 粵拼及 CanCLID 讀音');
  UpdatesPage.Add('香港常用字及字頻');
  UpdatesPage.Add('Cangjie3-Plus 公用倉頡字庫');
  if LoadStringsFromFile(AddBackslash(WizardDirValue) + 'update-policy.txt', Existing) then begin
    for I := 0 to 3 do
      for J := 0 to GetArrayLength(Existing) - 1 do
        if Trim(Existing[J]) = Keys[I] then UpdatesPage.Values[I] := True;
  end else
    for I := 0 to 3 do UpdatesPage.Values[I] := True;

  FontsPage := CreateInputOptionPage(UpdatesPage.ID, '選用字型',
    '按需要下載並安裝缺少的字型',
    '略過時會使用 Windows 後備字型。',
    False, False);
  TermesIndex := -1;
  KaiIndex := -1;
  if not HasTermes then
    TermesIndex := FontsPage.Add('TeX Gyre Termes（CTAN）');
  if not HasKai then
    KaiIndex := FontsPage.Add('TW-Kai 全字庫正楷體（數位發展部）');
  DownloadPage := CreateOutputProgressPage('下載字型', '正在從官方來源下載選用字型');
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = FontsPage.ID) and (TermesIndex = -1) and (KaiIndex = -1);
end;

function InstallTermes: Boolean;
begin
  Result := TermesReady;
end;

function InstallKai: Boolean;
begin
  Result := KaiReady;
end;

function DownloadProgress(const Url, FileName: String; const Progress, Total: Int64): Boolean;
begin
  DownloadPage.SetProgress(Progress div 1024, Total div 1024);
  Result := True;
end;

procedure RequestFonts;
var
  FontPath: String;
begin
  if TermesIndex >= 0 then
    if FontsPage.Values[TermesIndex] and not HasTermes then begin
      DownloadPage.SetText('TeX Gyre Termes', 'CTAN');
      DownloadPage.Show;
      try
        try
          DownloadTemporaryFile(TermesUrl, 'texgyretermes-regular.otf', TermesHash, @DownloadProgress);
          TermesReady := True;
        except
          Log(GetExceptionMessage);
          SuppressibleMsgBox('TeX Gyre Termes 暫時下載不到。安裝會繼續並使用後備字型。',
            mbInformation, MB_OK, IDOK);
        end;
      finally
        DownloadPage.Hide;
      end;
    end;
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
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  AppDir, Prefix, Path: String;
begin
  Result := '';
  AppDir := ExpandConstant('{app}');
  if CompareText(AppDir, ExpandConstant('{autopf}\OxideIME')) <> 0 then begin
    Result := '請使用 Program Files 下的 OxideIME 安裝目錄。';
    exit;
  end;
  Prefix := AppDir + '\outputs\';
  if RegQueryStringValue(HKLM64, ClassKey, '', Path) then
    if CompareText(Copy(Path, 1, Length(Prefix)), Prefix) <> 0 then begin
      Result := '已有經開發腳本註冊的輸入法。請先解除開發版登錄後再執行安裝程式。';
      exit;
    end;
  if not WizardSilent then RequestFonts;
end;

function SelectedUpdates: String;
var
  I: Integer;
begin
  Result := '';
  for I := 0 to 3 do
    if UpdatesPage.Values[I] then begin
      if Result <> '' then Result := Result + ',';
      Result := Result + Keys[I];
    end;
  if Result = '' then Result := '-';
end;

procedure ManageInstall(const Arguments: String);
var
  Code, I: Integer;
  Output: TExecOutput;
  ErrorText: String;
begin
  if not ExecAndCaptureOutputWithNativeSysDir(ExpandConstant('{#PS}'),
    '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' +
    ExpandConstant('{app}\installer\manage.ps1') + '" -Action ' + Arguments,
    ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Code, Output) then
    RaiseException('無法啟動輸入法安裝工具。');
  for I := 0 to GetArrayLength(Output.StdOut) - 1 do Log(Output.StdOut[I]);
  if Code <> 0 then begin
    ErrorText := '';
    for I := 0 to GetArrayLength(Output.StdErr) - 1 do begin
      Log(Output.StdErr[I]);
      if ErrorText = '' then ErrorText := Output.StdErr[I];
    end;
    RaiseException('輸入法登錄或更新排程設定失敗。' + #13#10 + ErrorText);
  end;
end;

function RunUserDataAction(const Action: String): Boolean;
var
  Code: Integer;
begin
  Result := ExecAsOriginalUser(ExpandConstant('{#PS}'),
    '-NoProfile -STA -NonInteractive -ExecutionPolicy Bypass -File "' +
    ExpandConstant('{app}\scripts\maintenance.ps1') + '" -Action ' + Action,
    ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep = ssPostInstall then begin
    try
      ManageInstall('Install -Version {#Release} -Updates "' + SelectedUpdates + '"');
    except
      InstallError := GetExceptionMessage;
      SuppressibleMsgBox(InstallError, mbError, MB_OK, IDOK);
      exit;
    end;
    if (not WizardSilent) and DataPage.Values[0] then
      if not RunUserDataAction('SelectData') then
        SuppressibleMsgBox('未能套用新資料目錄，會沿用目前的資料目錄。', mbInformation, MB_OK, IDOK);
    if not RunUserDataAction('InitializeData') then
      Log('未能建立私人資料目錄。');
    if not ExecAsOriginalUser(ExpandConstant('{app}\outputs\{#Broker}'), '',
      ExpandConstant('{app}'), SW_HIDE, ewNoWait, Code) then
      Log('字庫服務會在下一次登入時啟動。');
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if InstallError <> '' then Result := 10;
end;

procedure CurPageChanged(PageID: Integer);
begin
  if (PageID = wpFinished) and (InstallError <> '') then
    WizardForm.FinishedLabel.Caption := InstallError;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then ManageInstall('Uninstall');
end;
