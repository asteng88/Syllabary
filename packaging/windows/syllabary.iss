; Inno Setup 6 installer script for Syllabary (Windows x64)
; Compiles via ISCC.exe in GitHub Actions with app\assets\icons\syllabary.ico embedded.

#ifndef AppVersion
  #define AppVersion "0.4.1"
#endif

#define AppName "Syllabary"
#define AppPublisher "Station 88 Retro (asteng88)"
#define AppURL "https://github.com/asteng88/Syllabary"
#define AppExeName "Syllabary.exe"

[Setup]
AppId={{4E7A91C3-2D58-4F10-8C62-9A31F8E00505}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile=..\..\LICENSE
OutputDir=..\..\release-artifacts
OutputBaseFilename=Syllabary-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\app\assets\icons\syllabary.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\dist\Syllabary\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Comment: "Fast 100% Offline Desktop Word Processor & PDF/DOCX/ODT Studio"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Tasks: desktopicon; Comment: "Fast 100% Offline Desktop Word Processor & PDF/DOCX/ODT Studio"

[UninstallDelete]
Type: filesandordirs; Name: "{app}"

[Run]
Filename: "{app}\{#AppExeName}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent
