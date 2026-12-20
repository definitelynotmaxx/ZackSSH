; Inno Setup script for the ZackSSH desktop installer.
;
; Per-user install (no admin prompt) into %LOCALAPPDATA%\Programs\ZackSSH with
; Start Menu / optional desktop shortcuts, an Apps & Features entry, and both
; the GUI (zack-app.exe) and the CLI (zack.exe) placed in the install folder.
; The install folder is added to the user PATH so `zack` works in new shells.
;
; Build with installer\build-installer.ps1, or directly:
;   "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" installer\zackssh.iss

#define AppName "ZackSSH"
#define AppVersion "0.16.0"
#define AppPublisher "ZackSSH"
#define AppURL "https://github.com/definitelynotmaxx/ZackSSH"
#define AppExeName "zack-app.exe"

[Setup]
AppId={{B7B0E7C4-3F6A-4F5E-9C2D-8A1D6E4C2B90}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
VersionInfoVersion={#AppVersion}.0
VersionInfoCompany={#AppPublisher}
VersionInfoDescription={#AppName} Setup
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=ZackSSH-Setup
SetupIconFile=zackssh.ico
UninstallDisplayIcon={app}\zackssh.ico
UninstallDisplayName={#AppName}
WizardImageFile=wizard-large.bmp
WizardSmallImageFile=wizard-small.bmp
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
ChangesEnvironment=yes
CloseApplications=yes
MinVersion=10.0

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\dist\zack-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\zack.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "zackssh.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\zackssh.ico"; Comment: "{#AppName} SSH client"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\zackssh.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Registry]
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Check: NeedsAddPath('{app}')

[Code]
function NeedsAddPath(Param: string): Boolean;
var
  OrigPath: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OrigPath) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Param) + ';', ';' + Uppercase(OrigPath) + ';') = 0;
end;

procedure RemoveFromPath(Param: string);
var
  OrigPath, NewPath, Item: string;
  Start, P, L: Integer;
  First: Boolean;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OrigPath) then
    exit;
  NewPath := '';
  First := True;
  Start := 1;
  L := Length(OrigPath);
  while Start <= L + 1 do
  begin
    P := Pos(';', Copy(OrigPath, Start, L - Start + 1));
    if P > 0 then
    begin
      Item := Copy(OrigPath, Start, P - 1);
      Start := Start + P;
    end
    else
    begin
      Item := Copy(OrigPath, Start, L - Start + 1);
      Start := L + 2;
    end;
    if (Item <> '') and (CompareText(Item, Param) <> 0) then
    begin
      if not First then
        NewPath := NewPath + ';';
      NewPath := NewPath + Item;
      First := False;
    end;
  end;
  if CompareText(NewPath, OrigPath) <> 0 then
    RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', NewPath);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
