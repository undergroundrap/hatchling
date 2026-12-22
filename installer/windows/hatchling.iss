; The Windows setup. It holds a release's files and installs for this user alone,
; with no administrator rights; setup.ps1 does the rest, in a console the owner
; can see. Nothing here asks for a key, a PIN or a code.
;
;   ISCC.exe /DReleaseDir=<dir> /DAppVersion=0.11.0 installer\windows\hatchling.iss
;
; <dir> holds what a release publishes: the programs, hatchling-ui.tar.gz,
; hatchling-installer.tar.gz, the verified Room artifacts and SHA256SUMS.
#define AppName "Hatchling"
#ifndef AppVersion
  #define AppVersion "0.11.0"
#endif
#ifndef ReleaseDir
  #error Pass /DReleaseDir=<dir>, a directory of release files.
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef Distro
  #define Distro "hatchling-wsl"
#endif
#define Script "powershell.exe"
; RemoteSigned, not Bypass: enough for scripts installed here, and with Bypass and the
; Startup entry together, Microsoft Defender calls this setup a trojan (Bearfoos.A!ml,
; a machine-learning guess). Scan each build before publishing it.
#define Run "-NoProfile -ExecutionPolicy RemoteSigned -File"

[Setup]
AppId={{7E0C6A52-4F0B-4B6E-9C3E-5A1D8E2B9F41}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Ocean Bennett
AppCopyright=Copyright (c) 2026 Ocean Bennett
AppPublisherURL=https://github.com/undergroundrap/hatchling
DefaultDirName={autopf}\Hatchling
DefaultGroupName=Hatchling
DisableProgramGroupPage=yes
DisableWelcomePage=no
SetupIconFile=..\..\frontend\public\favicon.ico
WizardSmallImageFile=wizard-small.bmp
WizardImageFile=wizard-large.bmp
UninstallDisplayIcon={app}\hatchling.ico
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Hatchling-{#AppVersion}-Setup
Compression=lzma
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=Hatchling
InfoBeforeFile=notice.txt

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
WelcomeLabel1=Hatchling {#AppVersion}
WelcomeLabel2=Secure infrastructure for always-on AI agents you own.%n%nCreated by Ocean Bennett.%nCopyright (c) 2026 Ocean Bennett.

[Files]
Source: "common.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "common.ps1"; DestDir: "{tmp}"; Flags: ignoreversion
Source: "setup.ps1"; DestDir: "{tmp}"; Flags: ignoreversion
Source: "open.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "broker.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "compact.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\frontend\public\favicon.ico"; DestDir: "{app}"; DestName: "hatchling.ico"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "{#ReleaseDir}\*"; DestDir: "{tmp}\release"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Hatchling"; Filename: "{#Script}"; Parameters: "{#Run} ""{app}\open.ps1"" -Distro {#Distro}"; IconFilename: "{app}\hatchling.ico"; Comment: "Open Hatchling"
Name: "{autoprograms}\Hatchling Tools\Protect your vault"; Filename: "{#Script}"; Parameters: "{#Run} ""{app}\broker.ps1"" -Distro {#Distro} -Do protect"; IconFilename: "{app}\hatchling.ico"
Name: "{autoprograms}\Hatchling Tools\Make a backup"; Filename: "{#Script}"; Parameters: "{#Run} ""{app}\broker.ps1"" -Distro {#Distro} -Do backup"; IconFilename: "{app}\hatchling.ico"
Name: "{autoprograms}\Hatchling Tools\Unlock"; Filename: "{#Script}"; Parameters: "{#Run} ""{app}\broker.ps1"" -Distro {#Distro} -Do unlock"; IconFilename: "{app}\hatchling.ico"
Name: "{autoprograms}\Hatchling Tools\Turn on voice"; Filename: "{#Script}"; Parameters: "{#Run} ""{app}\broker.ps1"" -Distro {#Distro} -Do voice"; IconFilename: "{app}\hatchling.ico"
; The one tool that asks for an administrator, for the compaction alone (#520).
Name: "{autoprograms}\Hatchling Tools\Free up disk space"; Filename: "{#Script}"; Parameters: "{#Run} ""{app}\compact.ps1"" -Distro {#Distro}"; IconFilename: "{app}\hatchling.ico"
; WSL stops a distro soon after its last terminal closes: this keeps it running
; while the owner is logged in, with no window.
Name: "{userstartup}\Hatchling"; Filename: "{sys}\conhost.exe"; Parameters: "--headless wsl.exe -d {#Distro} --exec sleep infinity"; Tasks: keeprunning

[Tasks]
Name: "keeprunning"; Description: "Keep Hatchling running while I'm logged in (recommended)"
Name: "backupfirst"; Description: "Make a backup before updating (recommended). With a security key, it asks for your PIN and a touch"; Check: Updating

[Run]
Filename: "{#Script}"; Parameters: "{#Run} ""{app}\open.ps1"" -Distro {#Distro}"; Description: "Open Hatchling"; Check: WslSetupSucceeded; Flags: postinstall nowait skipifsilent

[UninstallRun]
Filename: "wsl.exe"; Parameters: "--terminate {#Distro}"; Flags: runhidden; RunOnceId: "StopDistro"

[Code]
var
  ModelPage: TInputOptionWizardPage;
  MorePage: TInputOptionWizardPage;
  WasInstalled: Boolean;
  WslInstalled: Boolean;

// The wizard's files can exist after a refusal. A fresh hosted install can also
// leave an environment with both model fields empty before a key is supplied.
function InitializeSetup: Boolean;
var
  Code: Integer;
begin
  Code := -1;
  WasInstalled := Exec(ExpandConstant('{sys}\wsl.exe'),
    '-d {#Distro} -u root --exec sh -c "p=/etc/hatchling/hatchling.env; test -f $p && ! (' +
    'grep -qx HATCHLING_SCHEDULER_MODEL_ENDPOINT= $p && grep -qx HATCHLING_SCHEDULER_MODEL_NAME= $p && ' +
    'test $(grep -cE ''^[[:space:]]*HATCHLING_SCHEDULER_MODEL_(ENDPOINT|NAME)[[:space:]]*='' $p) = 2)"', '',
    SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
  Result := True;
end;

procedure InitializeWizard;
begin
  ModelPage := CreateInputOptionPage(wpSelectTasks, 'Choose a model',
    'What Hatchling thinks with.',
    'The next page can set up more, to switch between. Either way, Hatchling runs on this PC.', True, False);
  ModelPage.Add('On this PC, with Ollama in Hatchling''s own WSL distro: private, and needs a good GPU and about 7 GB. An Ollama on Windows isn''t used');
  ModelPage.Add('Hosted, with OpenRouter: no GPU needed, and your messages go to a provider. You''ll need a key; a free one works');
  ModelPage.Add('Hosted, with OpenAI''s own API: no GPU needed, and your messages go to OpenAI. Paid: a key, and a $100-a-month spend limit is set');
  ModelPage.Add('Hosted, with Anthropic''s own API: no GPU needed, and your messages go to Anthropic. Paid: a key, and a $100-a-month spend limit is set');
  ModelPage.Values[0] := True;
  // The hosted ones, in the same order.
  MorePage := CreateInputOptionPage(ModelPage.ID, 'Set up more models',
    'To switch between in the app, whenever you like.',
    'Tick any you have a key for. Setup asks for each key in turn, in its console. You can also set these up later.', False, False);
  MorePage.Add('OpenRouter: your messages go to a provider while you use it. A free key works');
  MorePage.Add('OpenAI''s own API: your messages go to OpenAI while you use it. Paid, with a $100-a-month spend limit');
  MorePage.Add('Anthropic''s own API: your messages go to Anthropic while you use it. Paid, with a $100-a-month spend limit');
end;

function Updating: Boolean;
begin
  Result := WasInstalled;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := Updating and ((PageID = ModelPage.ID) or (PageID = MorePage.ID));
end;

// The providers ticked to set up beside the model chosen, as setup.ps1 takes
// them. The one chosen is never among them.
function MoreArguments: String;
begin
  Result := '';
  if MorePage.Values[0] and not ModelPage.Values[1] then Result := Result + ',openrouter';
  if MorePage.Values[1] and not ModelPage.Values[2] then Result := Result + ',openai';
  if MorePage.Values[2] and not ModelPage.Values[3] then Result := Result + ',anthropic';
  if Result <> '' then Result := ' -Add ' + Copy(Result, 2, Length(Result) - 1);
end;

function SetupArguments: String;
begin
  if Updating then begin
    if WizardIsTaskSelected('backupfirst') then Result := '-Backup' else Result := '';
  end
  else if ModelPage.Values[1] then Result := '-Hosted openrouter' + MoreArguments
  else if ModelPage.Values[2] then Result := '-Hosted openai' + MoreArguments
  else if ModelPage.Values[3] then Result := '-Hosted anthropic' + MoreArguments
  else Result := MoreArguments;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Args: String;
  Code: Integer;
begin
  if CurStep <> ssPostInstall then Exit;
  WizardForm.StatusLabel.Caption := 'Setting Hatchling up in WSL. Follow the console window.';
  Args := ExpandConstant('{#Run} "{tmp}\setup.ps1" -Distro {#Distro} -Version {#AppVersion} -BundledRoom') + ' ' + SetupArguments;
  if WizardSilent then Args := Args + ' -Unattended';
  Code := -1;
  WslInstalled := Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    Args, '', SW_SHOW, ewWaitUntilTerminated, Code) and (Code = 0);
  Log(Format('WSL setup exit code: %d', [Code]));
end;

function WslSetupSucceeded: Boolean;
begin
  Result := WslInstalled;
end;

procedure CurPageChanged(CurPageID: Integer);
var
  I: Integer;
begin
  // The model chosen can't be ticked again.
  if CurPageID = MorePage.ID then
    for I := 0 to 2 do begin
      if ModelPage.Values[I + 1] then MorePage.Values[I] := False;
      MorePage.CheckListBox.ItemEnabled[I] := not ModelPage.Values[I + 1];
    end;
  if (CurPageID = wpFinished) and not WslInstalled then begin
    WizardForm.FinishedHeadingLabel.Caption := 'Hatchling setup did not finish';
    WizardForm.FinishedLabel.Caption := 'Check the WSL setup message, fix the problem, and run this Setup again.';
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  if WslInstalled then Result := 0 else Result := 1;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Code: Integer;
begin
  if CurUninstallStep <> usPostUninstall then Exit;
  // With no one to ask, as under a package manager, data stays.
  if UninstallSilent then Exit;
  if MsgBox('Delete your Hatchling data too? This removes the WSL distro {#Distro}, with your vault, conversations and memory. It can''t be undone.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
    Exec('wsl.exe', '--unregister {#Distro}', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;
