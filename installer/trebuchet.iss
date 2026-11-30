; Setup of the Rust Trebuchet (branch masterinrust). Same AppId as the C# setup (build_setup.iss), so it replaces an
; installed 0.9.x in place; settings, saves and downloaded data are not touched (they live in %APPDATA%, Documents
; and %ProgramData%, and the Rust version reads the same files).
;
; Build: cargo build --release -p trebuchet-app -p boulder  (Windows, MSVC)
;        .tools\InnoSetup6\ISCC.exe /DAppVersion=<version> installer\trebuchet.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define BinDir "..\target\release"
#define AppExeName "Trebuchet.exe"
#define AppName "Tot!Trebuchet"
#define AppPublisher "Totchinuko, Midnight-Vortex"
#define AppURL "https://github.com/Midnight-Vortex/Trebuchet"

[Setup]
AppId={{969822EF-2BED-42AA-8BD2-232206B94EEC}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}
AppUpdatesURL={#AppURL}
DefaultDirName={autopf}\Trebuchet
DisableDirPage=no
UsePreviousAppDir=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UninstallDisplayIcon={app}\{#AppExeName}
SetupIconFile=..\crates\trebuchet-app\assets\icon\trebuchet.ico
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultGroupName=Trebuchet
AllowNoIcons=yes
LicenseFile=..\LICENSE.txt
OutputDir=..\Deploy
OutputBaseFilename=trebuchet
SolidCompression=yes
WizardStyle=modern

[Dirs]
; The install folder and its logs stay writable even when installed to Program Files (debug log, as before).
Name: "{app}"; Permissions: users-modify
Name: "{app}\logs"; Permissions: users-modify

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; Files of the C# version that the Rust version does not have (it is one executable plus boulder.exe).
Type: files; Name: "{app}\*.dll"
Type: files; Name: "{app}\*.pdb"
Type: files; Name: "{app}\*.deps.json"
Type: files; Name: "{app}\*.runtimeconfig.json"

[Files]
Source: "{#BinDir}\trebuchet.exe"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion
Source: "{#BinDir}\boulder.exe"; DestDir: "{app}"; DestName: "boulder.exe"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Messages]
FinishedLabel=Setup has finished installing [name] on your computer.%n%nStart Trebuchet from the Start menu, a desktop shortcut, or the installation folder.
FinishedLabelNoIcons=Setup has finished installing [name] on your computer.%n%nStart Trebuchet.exe from the installation folder.

; As in the C# setup: Trebuchet is deliberately not launched by Setup. On affected Windows versions, Setup's
; RedirectionGuard reaches the launched application and Conan, blocking the Saved junctions (error 448).

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  mres: integer;
begin
  case CurUninstallStep of
    usPostUninstall:
      begin
        mres := MsgBox('Do you want to Remove server/workshop files?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2)
        if mres = IDYES then
          DelTree(ExpandConstant('{commonappdata}\totchinuko\trebuchet'), True, True, True);
      end;
  end;
end;
