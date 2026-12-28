; The setup program and the package for updates. tools\package.ps1 compiles this file twice with the
; definitions below.
;
; Based on crates\zed\resources\windows\zed.iss of Zed, GPL-3.0-or-later, changed in December 2026.
;
;   Name, Id, Executable, Publisher, Repository, Version, Icon
;   Stage         folder with everything to install
;   OutputDir, OutputName
;   Toolchains    folder of the EDA tools, defined for the setup program only

#define Exe Executable + ".exe"
#define AppUserModelId Publisher + "." + Name

[Setup]
; Windows knows the installation by this. It stays the same for all versions, even under a new name.
AppId={{30EA6B35-918C-4D69-8924-4AC2663ACEF8}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher={#Publisher}
AppPublisherURL=https://github.com/{#Repository}
AppSupportURL=https://github.com/{#Repository}/issues
AppUpdatesURL=https://github.com/{#Repository}/releases
AppCopyright=Copyright 2022 - 2025 Zed Industries, Inc., 2026 {#Publisher}
VersionInfoVersion={#Version}
LicenseFile={#Stage}\licenses\LICENSE-GPL
SetupIconFile={#Icon}
UninstallDisplayIcon={app}\{#Exe}
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}

; For one user, so that neither the installation nor an update needs an administrator.
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#Name}
DisableProgramGroupPage=yes
DisableReadyPage=yes
WizardStyle=modern
MinVersion=10.0.17763
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

Compression=lzma2/max
SolidCompression=yes
LZMANumBlockThreads=4

ChangesEnvironment=yes
ChangesAssociations=yes
CloseApplications=force
RestartApplications=no
; The editor creates it as long as it runs: crates\zed\src\zed\windows_only_instance.rs
AppMutex={code:GetAppMutex}
SetupMutex={#Id}-Setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "contextmenu"; Description: "Add ""Open with {#Name}"" to the menus of files and folders in Explorer"; GroupDescription: "Other:"
Name: "filetypes"; Description: "Offer {#Name} for Verilog, SystemVerilog and waveform files"; GroupDescription: "Other:"
Name: "addtopath"; Description: "Add the commands {#Id} and {#Executable}-cli to PATH"; GroupDescription: "Other:"

[Dirs]
Name: "{app}"; AfterInstall: ProtectFolder

[Files]
; An update cannot replace files of the running program. It goes to a folder of its own, and
; auto_update_helper.exe moves it to its place: crates\auto_update_helper\src\updater.rs
Source: "{#Stage}\{#Exe}"; DestDir: "{code:GetInstallDir}"; Flags: ignoreversion
Source: "{#Stage}\conpty.dll"; DestDir: "{code:GetInstallDir}"; Flags: ignoreversion
Source: "{#Stage}\x64\*"; DestDir: "{code:GetInstallDir}\x64"; Flags: ignoreversion
Source: "{#Stage}\bin\*"; DestDir: "{code:GetInstallDir}\bin"; Flags: ignoreversion
Source: "{#Stage}\licenses\*"; DestDir: "{code:GetInstallDir}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#Stage}\tools\*"; DestDir: "{app}\tools"; Flags: ignoreversion
#ifdef Toolchains
Source: "{#Toolchains}\*"; Excludes: "\_downloads,\.verified.json"; DestDir: "{code:GetInstallDir}\toolchains"; Flags: ignoreversion recursesubdirs
#endif

[InstallDelete]
; Files of another version of the tools must not stay among the new ones.
#ifdef Toolchains
Type: filesandordirs; Name: "{app}\toolchains"; Check: not IsUpdating
#endif
Type: filesandordirs; Name: "{app}\install"

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#Exe}"; AppUserModelID: "{#AppUserModelId}"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\{#Exe}"; Tasks: desktopicon; AppUserModelID: "{#AppUserModelId}"

[Run]
Filename: "{app}\{#Exe}"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What updates and the program itself have put there, which the uninstaller has no list of.
Type: files; Name: "{app}\{#Exe}"
Type: files; Name: "{app}\conpty.dll"
Type: filesandordirs; Name: "{app}\bin"
Type: filesandordirs; Name: "{app}\install"
Type: filesandordirs; Name: "{app}\licenses"
Type: filesandordirs; Name: "{app}\old"
Type: filesandordirs; Name: "{app}\toolchains"
Type: filesandordirs; Name: "{app}\tools"
Type: filesandordirs; Name: "{app}\updates"
Type: filesandordirs; Name: "{app}\x64"
; Builds of projects whose path has a space. They can be made again.
Type: filesandordirs; Name: "{commonappdata}\{#Id}"

[Registry]
#define Classes "Root: HKCU; Subkey: ""Software\Classes\"

; "Open with" for everything.
#sub MenuEntry
  #define Key Copy(Entries[Index], 1, Pos("|", Entries[Index]) - 1)
  #define Argument Copy(Entries[Index], Pos("|", Entries[Index]) + 1)
  #emit Classes + Key + "\shell\" + Id + """; ValueType: string; ValueData: ""Open with " + Name + """; Flags: uninsdeletekey; Tasks: contextmenu"
  #emit Classes + Key + "\shell\" + Id + """; ValueType: string; ValueName: ""Icon""; ValueData: ""{app}\" + Exe + """; Tasks: contextmenu"
  #emit Classes + Key + "\shell\" + Id + "\command""; ValueType: string; ValueData: """"""{app}\" + Exe + """"" """"" + Argument + """""""; Tasks: contextmenu"
#endsub
#dim Entries[4] {"*|%1", "Directory|%1", "Directory\Background|%V", "Drive|%1"}
#define Index
#for {Index = 0; Index < 4; Index++} MenuEntry

; What the editor is offered for. The user chooses what opens a file by default.
#sub FileType
  #define Extension Copy(Types[Index], 1, Pos("|", Types[Index]) - 1)
  #define Description Copy(Types[Index], Pos("|", Types[Index]) + 1)
  #define ProgId Id + "." + Extension
  #emit Classes + "." + Extension + """; Flags: uninsdeletekeyifempty; Tasks: filetypes"
  #emit Classes + "." + Extension + "\OpenWithProgids""; Flags: uninsdeletekeyifempty; Tasks: filetypes"
  #emit Classes + "." + Extension + "\OpenWithProgids""; ValueType: string; ValueName: """ + ProgId + """; ValueData: """"; Flags: uninsdeletevalue; Tasks: filetypes"
  #emit Classes + ProgId + """; ValueType: string; ValueData: """ + Description + """; Flags: uninsdeletekey; Tasks: filetypes"
  #emit Classes + ProgId + """; ValueType: string; ValueName: ""AppUserModelID""; ValueData: """ + AppUserModelId + """; Tasks: filetypes"
  #emit Classes + ProgId + "\DefaultIcon""; ValueType: string; ValueData: ""{app}\" + Exe + ",0""; Tasks: filetypes"
  #emit Classes + ProgId + "\shell\open\command""; ValueType: string; ValueData: """"""{app}\" + Exe + """"" """"%1""""""; Tasks: filetypes"
#endsub
#dim Types[7] {"sv|SystemVerilog source", "svh|SystemVerilog header", "v|Verilog source", "vh|Verilog header", "vcd|VCD waveforms", "fst|FST waveforms", "ghw|GHW waveforms"}
#for {Index = 0; Index < 7; Index++} FileType

[Code]
const
  EnvironmentKey = 'Environment';

function IsUpdating(): Boolean;
begin
  Result := WizardSilent() and (CompareText(ExpandConstant('{param:update}'), 'true') = 0);
end;

function GetAppMutex(Param: String): String;
begin
  { The editor runs while it installs its own update. }
  if IsUpdating() then
    Result := ''
  else
    Result := '{#Name}-Editor-Stable-Instance-Mutex';
end;

function GetInstallDir(Param: String): String;
begin
  Result := ExpandConstant('{app}');
  if IsUpdating() then
    Result := Result + '\install';
end;

{ Only this user and administrators may change the program, wherever it is installed. A folder in the
  root of a drive would otherwise be open to everybody. }
procedure ProtectFolder();
var
  Permissions: String;
  ResultCode: Integer;
begin
  if IsUpdating() then
    exit;
  Permissions := ' /inheritancelevel:r /grant:r "*S-1-5-18:(OI)(CI)F" /grant:r "*S-1-5-32-544:(OI)(CI)F"' +
    ' /grant:r "*S-1-5-11:(OI)(CI)RX" /grant:r "*S-1-3-0:(OI)(CI)F"' +
    ' /grant:r "' + GetUserNameString() + ':(OI)(CI)F"';
  Exec(ExpandConstant('{sys}\icacls.exe'), ExpandConstant('"{app}"') + Permissions, '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode);
end;

{ Leaves every other entry of the user's PATH as it is. }
procedure SetInPath(Folder: String; IsWanted: Boolean);
var
  Path: String;
  Entries, Kept: TArrayOfString;
  I, Count: Integer;
begin
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Path) then
    Path := '';
  if IsWanted = (Pos(';' + Lowercase(Folder) + ';', ';' + Lowercase(Path) + ';') > 0) then
    exit;
  Entries := StringSplit(Path, [';'], stExcludeEmpty);
  SetArrayLength(Kept, GetArrayLength(Entries) + 1);
  Count := 0;
  for I := 0 to GetArrayLength(Entries) - 1 do
    if CompareText(Entries[I], Folder) <> 0 then
    begin
      Kept[Count] := Entries[I];
      Count := Count + 1;
    end;
  if IsWanted then
  begin
    Kept[Count] := Folder;
    Count := Count + 1;
  end;
  SetArrayLength(Kept, Count);
  RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', StringJoin(';', Kept));
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep <> ssPostInstall then
    exit;
  if IsUpdating() then
  begin
    { The editor moves the files to their place when it finds this one: finalize_auto_update_on_quit }
    ForceDirectories(ExpandConstant('{app}\updates'));
    SaveStringToFile(ExpandConstant('{app}\updates\versions.txt'), '{#Version}' + #13#10, True);
  end
  else
    SetInPath(ExpandConstant('{app}\bin'), WizardIsTaskSelected('addtopath'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    SetInPath(ExpandConstant('{app}\bin'), False);
end;
