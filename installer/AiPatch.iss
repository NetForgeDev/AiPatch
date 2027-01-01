#ifndef MyAppVersion
  #define MyAppVersion "2.7.0-beta.2"
#endif

[Setup]
AppId={{8E9B3C2A-6F41-4A1E-9B2D-7C1F5A3E9D40}
AppName=AiPatch
AppVersion={#MyAppVersion}
AppVerName=AiPatch {#MyAppVersion}
AppPublisher=NetForgeDev
AppPublisherURL=https://github.com/NetForgeDev/AiPatch
AppSupportURL=https://github.com/NetForgeDev/AiPatch/issues
AppUpdatesURL=https://github.com/NetForgeDev/AiPatch/releases
DefaultDirName={autopf}\AiPatch
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\release
OutputBaseFilename=AiPatch-Setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\AiPatch.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
RestartApplications=yes
AppMutex=Local\NetForgeDev_AiPatch_Instance

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\AiPatch.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\NOTICE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\AiPatch"; Filename: "{app}\AiPatch.exe"
Name: "{autodesktop}\AiPatch"; Filename: "{app}\AiPatch.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\AiPatch.exe"; Description: "{cm:LaunchProgram,AiPatch}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\AiPatch.exe"; Flags: nowait postinstall; Check: ShouldRelaunchAfterSilent

[UninstallDelete]
Type: files; Name: "{app}\.installed"
Type: files; Name: "{app}\AiPatch.exe.old"
Type: files; Name: "{app}\AiPatch.exe.new"

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    SaveStringToFile(ExpandConstant('{app}\.installed'), 'installed', False);
  end;
end;

function ShouldRelaunchAfterSilent: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:relaunch|0}') = '1');
end;