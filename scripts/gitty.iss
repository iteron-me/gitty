; Inno Setup 6 installer script for Gitty (Windows x64)
; Invoked via: iscc /DAppVersion=0.1.0 /DStageDir=..\dist\windows-stage /DOutputDir=..\dist scripts\gitty.iss

#ifndef AppVersion
  #define AppVersion "0.0.1"
#endif
#ifndef StageDir
  #define StageDir "..\dist\windows-stage"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

[Setup]
AppId={{8D69D8B4-9D49-4B18-A763-4E2F3A8B91C2}
AppName=Gitty
AppVersion={#AppVersion}
AppPublisher=iteron-me
AppPublisherURL=https://github.com/iteron-me/gitty
AppSupportURL=https://github.com/iteron-me/gitty/issues
DefaultDirName={localappdata}\Programs\Gitty
DefaultGroupName=Gitty
PrivilegesRequired=lowest
ChangesEnvironment=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\assets\icons\gitty.ico
UninstallDisplayIcon={app}\Gitty.exe
OutputDir={#OutputDir}
OutputBaseFilename=Gitty-v{#AppVersion}-windows-x64-setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "Add 'gitty' CLI to user PATH"; GroupDescription: "Command Line:"; Flags: checkedonce

[Files]
Source: "{#StageDir}\Gitty.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\bin\gitty.exe"; DestDir: "{app}\bin"; Flags: ignoreversion

[Icons]
Name: "{group}\Gitty"; Filename: "{app}\Gitty.exe"
Name: "{group}\Uninstall Gitty"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Gitty"; Filename: "{app}\Gitty.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Gitty.exe"; Description: "{cm:LaunchProgram,Gitty}"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvironmentKey = 'Environment';

procedure AddToUserPath(DirToAdd: string);
var
  CurrentPath: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvironmentKey, 'Path', CurrentPath) then
    CurrentPath := '';

  if Pos(';' + Uppercase(DirToAdd) + ';', ';' + Uppercase(CurrentPath) + ';') = 0 then
  begin
    if (Length(CurrentPath) > 0) and (CurrentPath[Length(CurrentPath)] <> ';') then
      CurrentPath := CurrentPath + ';';
    CurrentPath := CurrentPath + DirToAdd;
    RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvironmentKey, 'Path', CurrentPath);
  end;
end;

procedure RemoveFromUserPath(DirToRemove: string);
var
  CurrentPath, UpperDir, Part, NewPath: string;
  P: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvironmentKey, 'Path', CurrentPath) then
    Exit;

  UpperDir := Uppercase(DirToRemove);
  NewPath := '';
  while Length(CurrentPath) > 0 do
  begin
    P := Pos(';', CurrentPath);
    if P > 0 then
    begin
      Part := Copy(CurrentPath, 1, P - 1);
      Delete(CurrentPath, 1, P);
    end
    else
    begin
      Part := CurrentPath;
      CurrentPath := '';
    end;

    if (Length(Part) > 0) and (Uppercase(Part) <> UpperDir) then
    begin
      if Length(NewPath) > 0 then
        NewPath := NewPath + ';';
      NewPath := NewPath + Part;
    end;
  end;

  RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvironmentKey, 'Path', NewPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    // Clean up legacy root PATH entry from earlier installs so `gitty` resolves cleanly to `{app}\bin\gitty.exe`
    RemoveFromUserPath(ExpandConstant('{app}'));
    if WizardIsTaskSelected('addtopath') then
      AddToUserPath(ExpandConstant('{app}\bin'));
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveFromUserPath(ExpandConstant('{app}\bin'));
    RemoveFromUserPath(ExpandConstant('{app}'));
  end;
end;
