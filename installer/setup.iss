#ifndef AppVersion
  #define AppVersion "0.1.4"
#endif

[Setup]
AppId={{90A5F54C-3B9A-4D58-97CD-8648082F66D5}
AppName=NobodyFileManager
AppVersion={#AppVersion}
AppPublisher=CoMert
AppPublisherURL=https://github.com/afatsumert/NobodyFileManager
AppUpdatesURL=https://github.com/afatsumert/NobodyFileManager/releases
DefaultDirName={localappdata}\Programs\NobodyFileManager
DefaultGroupName=NobodyFileManager
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
UninstallDisplayIcon={app}\nfm.exe
OutputDir=..\dist
OutputBaseFilename=NobodyFileManager-Setup-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"

[Files]
Source: "..\target\release\nfm.exe"; DestDir: "{app}"; Flags: ignoreversion

[UninstallRun]
Filename: "{app}\nfm.exe"; Parameters: "--restore-folder-default"; RunOnceId: "RestoreFolderDefault"; Flags: skipifdoesntexist

[Icons]
Name: "{autoprograms}\NobodyFileManager"; Filename: "{app}\nfm.exe"
