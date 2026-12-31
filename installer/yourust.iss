#ifndef MyAppVersion
  #define MyAppVersion "3.0.3"
#endif
#ifndef StageDir
  #define StageDir "..\target\tmp\setup-stage\payload"
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif
#ifndef OutBaseFilename
  #define OutBaseFilename "YouRust-Setup-x64"
#endif
#ifndef IconFile
  #define IconFile "..\crates\yourust\assets\icon\icon.ico"
#endif

[Setup]
AppId={{7F4D2A9E-3C1B-4E8A-9B5C-2E6F8A1D0C4B}}
AppName=YouRust
AppVersion={#MyAppVersion}
AppVerName=YouRust {#MyAppVersion}
AppPublisher=YouRust
AppPublisherURL=https://github.com/vietanh151103/yourust
DefaultDirName={autopf}\YouRust
DefaultGroupName=YouRust
AllowNoIcons=yes
DisableProgramGroupPage=yes
DisableWelcomePage=no
DisableDirPage=no
DisableReadyPage=no
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern dynamic
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\yourust.ico
UninstallDisplayName=YouRust
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
CloseApplicationsFilter=*.exe,*.dll
RestartApplications=no
OutputDir={#OutDir}
OutputBaseFilename={#OutBaseFilename}
ChangesAssociations=yes

[Languages]
Name: "vietnamese"; MessagesFile: "compiler:Default.isl,Vietnamese.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
vietnamese.CreateDesktopIcon=Tạo lối tắt ngoài màn hình &Desktop
vietnamese.LaunchApp=Mở YouRust ngay sau khi cài đặt xong
vietnamese.AdditionalShortcuts=Lối tắt bổ sung:
english.CreateDesktopIcon=Create a &desktop shortcut
english.LaunchApp=Launch YouRust right after setup finishes
english.AdditionalShortcuts=Additional shortcuts:

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalShortcuts}"

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[InstallDelete]
Type: files; Name: "{app}\yourust-egui.exe"

[Registry]
Root: HKA; Subkey: "Software\Classes\yourust"; ValueType: string; ValueData: "URL:YouRust"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\yourust"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\yourust\shell\open\command"; ValueType: string; ValueData: """{app}\yourust.exe"" ""%1"""

[Icons]
Name: "{autoprograms}\YouRust"; Filename: "{app}\yourust.exe"; WorkingDir: "{app}"; IconFilename: "{app}\yourust.ico"
Name: "{autoprograms}\Uninstall YouRust"; Filename: "{uninstallexe}"
Name: "{autodesktop}\YouRust"; Filename: "{app}\yourust.exe"; WorkingDir: "{app}"; IconFilename: "{app}\yourust.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\yourust.exe"; Description: "{cm:LaunchApp}"; Flags: nowait postinstall skipifsilent
