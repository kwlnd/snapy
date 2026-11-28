; Inno Setup script for the snapy installer. CI builds it for every release:
;   iscc /DAppVersion=0.1.0 installer\snapy.iss
; The exes (snapy.exe, snapy-cli.exe) come from target\dist; the result lands in dist\.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{710D9E4D-C3BF-412C-AB32-A78ACEFF0A13}
AppName=Snapy
AppVersion={#AppVersion}
AppVerName=Snapy {#AppVersion}
AppPublisher=kwlnd
AppPublisherURL=https://github.com/kwlnd/snapy
DefaultDirName={autopf}\Snapy
DefaultGroupName=Snapy
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
; Per-user by default, no admin rights; the first page offers «for all users».
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=snapy-{#AppVersion}-setup
UninstallDisplayIcon={app}\snapy.exe
UninstallDisplayName=Snapy
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes
; The PATH task: new consoles see snapy-cli without signing out.
ChangesEnvironment=yes

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
ru.Autostart=Запускать вместе с Windows
en.Autostart=Run at Windows startup
ru.Launch=Запустить Snapy
en.Launch=Launch Snapy
ru.AddToPath=Добавить snapy-cli в PATH (команды для консоли и ИИ-агентов)
en.AddToPath=Add snapy-cli to PATH (console commands for AI agents)

[Tasks]
Name: "autostart"; Description: "{cm:Autostart}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "{cm:AddToPath}\"

[Files]
Source: "..\target\dist\snapy.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\dist\snapy-cli.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Snapy"; Filename: "{app}\snapy.exe"
Name: "{autodesktop}\Snapy"; Filename: "{app}\snapy.exe"; Tasks: desktopicon

[Registry]
; Same value the settings switch «Запускать вместе с Windows» toggles.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Snapy"; ValueData: """{app}\snapy.exe"""; Tasks: autostart; Flags: uninsdeletevalue
; «Open with» for pictures: `snapy.exe <image>` opens it on a board.
Root: HKA; Subkey: "Software\Classes\Applications\snapy.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Snapy"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\snapy.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\snapy.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\Applications\snapy.exe\SupportedTypes"; ValueType: string; ValueName: ".png"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\snapy.exe\SupportedTypes"; ValueType: string; ValueName: ".jpg"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\snapy.exe\SupportedTypes"; ValueType: string; ValueName: ".jpeg"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\snapy.exe\SupportedTypes"; ValueType: string; ValueName: ".snapy"; ValueData: ""
; .snapy boards open in snapy on a double click.
Root: HKA; Subkey: "Software\Classes\.snapy"; ValueType: string; ValueName: ""; ValueData: "Snapy.Board"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\Snapy.Board"; ValueType: string; ValueName: ""; ValueData: "Snapy board"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Snapy.Board\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\snapy.exe,0"
Root: HKA; Subkey: "Software\Classes\Snapy.Board\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\snapy.exe"" ""%1"""

; snapy-cli on the user's PATH (the uninstaller takes it out again, see [Code]).
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NotInPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\snapy.exe"; Description: "{cm:Launch}"; Flags: nowait postinstall skipifsilent
; A silent update from snapy itself (`/update=1`) starts it again.
Filename: "{app}\snapy.exe"; Flags: nowait; Check: IsSelfUpdate

[Code]
// A running snapy holds its exe: ask it to quit (it finishes its saves first).
// `snapy.exe --quit` returns once it is gone or after 15 s.
procedure QuitSnapy(const Exe: String);
var
  Code: Integer;
begin
  if FileExists(Exe) then
    Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  // The new exe knows --quit even when the installed one is older.
  ExtractTemporaryFile('snapy.exe');
  QuitSnapy(ExpandConstant('{tmp}\snapy.exe'));
  Result := '';
end;

// snapy's own updater runs the installer with /update=1.
function IsSelfUpdate(): Boolean;
begin
  Result := ExpandConstant('{param:update|0}') = '1';
end;

function InitializeUninstall(): Boolean;
begin
  QuitSnapy(ExpandConstant('{app}\snapy.exe'));
  Result := True;
end;

// Whether Dir is not yet one of the entries of the user's PATH.
function NotInPath(Dir: String): Boolean;
var
  Path: String;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

// Takes Dir out of the user's PATH, wherever it sits in it.
procedure RemoveFromPath(Dir: String);
var
  Path, Padded: String;
  P: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
    exit;
  Padded := ';' + Path + ';';
  P := Pos(';' + Uppercase(Dir) + ';', Uppercase(Padded));
  if P = 0 then
    exit;
  Delete(Padded, P, Length(Dir) + 1);
  Path := Copy(Padded, 2, Length(Padded) - 2);
  RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path);
end;

// The Run value may also come from the settings switch, without the task.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Snapy');
    RemoveFromPath(ExpandConstant('{app}'));
  end;
end;
