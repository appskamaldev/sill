; Sill for Windows: a per-user Setup.exe (Inno Setup 6), no administrator rights but for one step.
;
; Installs to %LOCALAPPDATA%\Programs\Sill (sill-host.exe, app\Sill.exe), a Start menu entry, and,
; if ticked, start at sign-in (HKCU Run "Sill", the same value the app's Network page sets). The
; Windows Firewall rule is the one elevated step (one UAC prompt, a fixed netsh command line, no
; script file): inbound TCP to sill-host.exe on its two default ports only (7455 the remote door,
; 7456 the home door) and on the Private profile only, which is where home Wi-Fi and Tailscale are;
; never Public. The ports keep a user-writable sill-host.exe path from opening any other port. The uninstaller removes the files, the Start menu entry, the
; sign-in entry and that rule (elevated, only if it is there; decided at uninstall), and keeps %LOCALAPPDATA%\Sill (the
; identity and paired devices) unless asked to remove it.
;
; Built by installer\build.ps1, which stages the files and passes Stage and AppVersion.

#ifndef Stage
  #define Stage "stage"
#endif
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define RuleName "Sill host (private networks and Tailscale)"

[Setup]
AppId={{7B2E5C1A-4D3F-4E8B-9A61-0C5D2F8E3B47}
AppName=Bridge
AppVersion={#AppVersion}
AppVerName=Bridge {#AppVersion}
AppPublisher=Bridge for Windows
VersionInfoVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\Sill
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 2004: process loopback (a window's own sound) and Windows Graphics Capture.
MinVersion=10.0.19041
OutputDir=Output
OutputBaseFilename=Sill-Setup-{#AppVersion}
SetupIconFile=..\host\assets\sill.ico
UninstallDisplayIcon={app}\sill-host.exe
UninstallDisplayName=Bridge
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
SetupLogging=yes

[Tasks]
Name: "autostart"; Description: "Start Bridge when I sign in"
Name: "firewall"; Description: "Let devices on private networks and Tailscale connect (asks once for administrator approval; never public networks)"

[Files]
Source: "{#Stage}\sill-host.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\sill-view.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\app\*"; DestDir: "{app}\app"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Stage}\README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; A newer app may have fewer files: the old ones go.
Type: filesandordirs; Name: "{app}\app"
; Shown as "Bridge" since 2026-11-29 (display only: files, folders, the Run value and the firewall
; rule keep "Sill"): the old Start menu entry goes.
Type: files; Name: "{userprograms}\Sill.lnk"

[UninstallDelete]
; Files the host or app wrote beside themselves, and the folder itself once empty.
Type: dirifempty; Name: "{app}\app"
Type: dirifempty; Name: "{app}"

[Icons]
Name: "{userprograms}\Bridge"; Filename: "{app}\app\Sill.exe"; WorkingDir: "{app}\app"; Comment: "Stream this PC to your iPhone or iPad"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Sill"; ValueData: """{app}\sill-host.exe"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
; The one elevated step: replace this rule by name, then add it.
Filename: "{sys}\cmd.exe"; Parameters: "/c netsh advfirewall firewall delete rule name=""{#RuleName}"" >nul & netsh advfirewall firewall add rule name=""{#RuleName}"" dir=in action=allow program=""{app}\sill-host.exe"" protocol=TCP localport=7455,7456 profile=private enable=yes"; Verb: runas; Flags: shellexec waituntilterminated runhidden; Tasks: firewall; StatusMsg: "Adding the Windows Firewall rule (private networks and Tailscale)..."
Filename: "{app}\sill-host.exe"; Description: "Start Bridge now"; Flags: postinstall nowait skipifsilent

[Code]
function FirewallRuleExists: Boolean;
var
  Code: Integer;
begin
  { Reading the rules needs no elevation: no UAC prompt when there is nothing to remove. }
  Result := Exec(ExpandConstant('{sys}\netsh.exe'),
    'advfirewall firewall show rule name="{#RuleName}"', '', SW_HIDE, ewWaitUntilTerminated, Code)
    and (Code = 0);
end;

{ Ends Image's processes, giving taskkill at most 10 s. Setup runs unelevated (lowest), so only this
  user's processes can be ended: no USERNAME filter, whose owner lookup hung taskkill on Kamal's
  laptop and left Setup on "Preparing to Install" (2026-11-29). }
procedure EndProcesses(Image: String);
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$p = Start-Process -FilePath ''' +
    ExpandConstant('{sys}\taskkill.exe') + ''' -ArgumentList ''/F /T /IM ' + Image +
    ''' -WindowStyle Hidden -PassThru; if (-not $p.WaitForExit(10000)) { $p.Kill() }"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure StopSill;
begin
  { This user's host, app and viewer (the files are about to change or go). }
  EndProcesses('sill-host.exe');
  EndProcesses('Sill.exe');
  EndProcesses('sill-view.exe');
  Sleep(500);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopSill;
  Result := '';
end;

function InitializeUninstall: Boolean;
begin
  StopSill;
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data: String;
  Code: Integer;
begin
  { The firewall rule, elevated (one UAC prompt), only if it is there. Decided now, at uninstall:
    an [UninstallRun] entry's Check runs at install time, before the rule exists, so the entry was
    never recorded and the rule stayed (Kamal's uninstall, 2026-11-28). }
  if (CurUninstallStep = usUninstall) and FirewallRuleExists then
    ShellExec('runas', ExpandConstant('{sys}\cmd.exe'),
      '/c netsh advfirewall firewall delete rule name="{#RuleName}"', '', SW_HIDE, ewWaitUntilTerminated, Code);
  if CurUninstallStep = usPostUninstall then
  begin
    { Also the sign-in entry the app's Network page may have set. }
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Sill');
    Data := ExpandConstant('{localappdata}\Sill');
    if (not UninstallSilent) and DirExists(Data) then
      if MsgBox('Also remove Bridge''s pairing data?' + #13#10 + #13#10 +
        'This is this PC''s identity and the list of paired iPhones and iPads (' + Data + '). ' +
        'Keep it to reinstall later without pairing again.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(Data, True, True, True);
  end;
end;
