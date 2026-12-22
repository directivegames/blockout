; Windows installer for Blockout (Inno Setup 6). `cargo xtask dist`
; compiles it from the staged package folder, after signing the exe:
;
;   ISCC /DVersion=0.1.0 /DFileVersion=0.1.0 /DSource=<stage folder>
;        /DOutputDir=<folder> /DOutputName=<file name without .exe>
;        platform\windows\installer.iss
;
; It asks whether to install for the current user (the default, no
; administrator rights, into %LOCALAPPDATA%\Programs\blockout) or for all
; users (Program Files); /CURRENTUSER and /ALLUSERS choose on the command
; line. Keep AppId: a new setup finds and replaces the install by it.
;
; The app updates itself by running a newer setup silently with
; /RELAUNCH=yes (dg-update's install.rs, from dg-app-kit), which starts it
; again afterwards. Do not change that command line or AppId without
; changing install.rs.

#ifndef Version
  #error Pass /DVersion=<version>
#endif
#ifndef FileVersion
  #define FileVersion Version
#endif
#ifndef Source
  #error Pass /DSource=<staged package folder>
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef OutputName
  #define OutputName "blockout-" + Version + "-windows-x64-setup"
#endif

#define Exe "blockout.exe"

[Setup]
AppId={{AE72D172-F815-42C3-AC03-7F800098F031}
AppName=Blockout
AppVersion={#Version}
AppVerName=Blockout {#Version}
AppPublisher=Directive Games
AppPublisherURL=https://github.com/directivegames/blockout
AppSupportURL=https://github.com/directivegames/blockout/issues
AppUpdatesURL=https://github.com/directivegames/blockout/releases
VersionInfoVersion={#FileVersion}
VersionInfoProductName=Blockout
VersionInfoDescription=Blockout Setup
DefaultDirName={autopf}\blockout
DefaultGroupName=Blockout
DisableProgramGroupPage=yes
DisableDirPage=auto
; Just me by default; the first page offers all users.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
SetupIconFile=..\..\crates\blockout\resources\blockout.ico
UninstallDisplayIcon={app}\{#Exe}
UninstallDisplayName=Blockout
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Close a running copy before replacing it.
CloseApplications=yes
CloseApplicationsFilter={#Exe}
RestartApplications=no

[Tasks]
Name: desktopicon; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Source}\{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\blockout-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\README.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Blockout"; Filename: "{app}\{#Exe}"
Name: "{autodesktop}\Blockout"; Filename: "{app}\{#Exe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#Exe}"; Description: "Start Blockout"; Flags: postinstall nowait skipifsilent
; After an update from the app (silent, /RELAUNCH=yes).
Filename: "{app}\{#Exe}"; Parameters: "{code:RelaunchParams}"; Flags: nowait runasoriginaluser; Check: Relaunch

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
function Relaunch: Boolean;
begin
  Result := WizardSilent and (CompareText(ExpandConstant('{param:relaunch|no}'), 'yes') = 0);
end;

{ The level that was open, from /OPEN=<file>. }
function RelaunchParams(Param: String): String;
begin
  Result := ExpandConstant('{param:open|}');
  if Result <> '' then
    Result := AddQuotes(Result);
end;
