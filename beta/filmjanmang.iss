; FilmJanMang beta installer (Inno Setup 6)
; Build: stage the files listed in [Files] into ..\beta-stage, then compile with Inno Setup 6.
; Per-user install, no admin rights. Unsigned: SmartScreen will warn.

#define AppName "FilmJanMang"
#define AppVersion "0.4.9"
#define StageDir "..\beta-stage"

[Setup]
AppId={{23285CA4-34DC-45B5-99C7-E5D9FEA70BBF}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Janmang Muse Lab
DefaultDirName={localappdata}\Programs\FilmJanMang
DefaultGroupName=FilmJanMang
PrivilegesRequired=lowest
OutputDir=..
OutputBaseFilename=FilmJanMang-{#AppVersion}-beta-setup
SetupIconFile={#StageDir}\filmjanmang.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
DisableProgramGroupPage=yes
UninstallDisplayName=FilmJanMang {#AppVersion} (beta)
UninstallDisplayIcon={app}\FilmJanMang.exe

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StageDir}\FilmJanMang.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\filmjanmang-bridge.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\FIRST_RUN.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\AGENT_SKILL.md"; DestDir: "{app}"; Flags: ignoreversion
; Personal skill file: install once, never overwrite on update, keep on uninstall.
Source: "{#StageDir}\AGENT_SKILL_PERSONAL.md"; DestDir: "{app}"; Flags: onlyifdoesntexist uninsneveruninstall
Source: "{#StageDir}\LICENSE-MIT"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#StageDir}\LICENSE-APACHE"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#StageDir}\NOTICE"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#StageDir}\ATTRIBUTION.md"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{group}\FilmJanMang"; Filename: "{app}\FilmJanMang.exe"
Name: "{group}\First run guide"; Filename: "{app}\FIRST_RUN.md"
Name: "{autodesktop}\FilmJanMang"; Filename: "{app}\FilmJanMang.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\FilmJanMang.exe"; Description: "{cm:LaunchProgram,FilmJanMang}"; Flags: nowait postinstall skipifsilent unchecked

[Code]
function WebView2Installed: Boolean;
var
  Version: String;
begin
  Result :=
    RegQueryStringValue(HKLM, 'SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) or
    RegQueryStringValue(HKCU, 'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version);
end;

function InitializeSetup: Boolean;
var
  ErrorCode: Integer;
begin
  Result := True;
  if not WebView2Installed then
  begin
    if MsgBox('Microsoft Edge WebView2 런타임이 없습니다.' + #13#10 +
              '프로그램은 설치되지만, 프로그램 안의 Muse 웹 페이지가 동작하지 않습니다.' + #13#10 +
              'Windows 11에는 기본 포함되어 있고, Windows 10에서는 따로 설치해야 할 수 있습니다.' + #13#10#13#10 +
              'WebView2 다운로드 페이지를 여시겠습니까?' + #13#10 +
              '(No를 눌러도 설치는 계속됩니다)',
              mbConfirmation, MB_YESNO) = IDYES then
      ShellExec('open', 'https://developer.microsoft.com/microsoft-edge/webview2/', '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ErrorCode: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    { The bridge keeps running after the editor closes so queued jobs
      survive; stop it here or its exe stays locked and behind. }
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM filmjanmang-bridge.exe /F', '',
         SW_HIDE, ewWaitUntilTerminated, ErrorCode);
    Sleep(500);
  end;
end;
