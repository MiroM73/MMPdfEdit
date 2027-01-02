; Setup of MM PdfEdit (Inno Setup 6, #128): per user, no administrator rights.
;
; Built by scripts\package.ps1 from the same folder as the release ZIP:
;   ISCC /DAppVersion=1.2.3 /DNumericVersion=1.2.3 /DSourceDir=... /DOutputDir=... /DOutputName=...
;        [/DIconFile=...] installer\mmpdfedit.iss
; See docs\releasing.md; what it does for the user is in docs\installing.md.
;
; This file is UTF-8 with a byte order mark (the Slovak texts).

#ifndef AppVersion
  #error Pass /DAppVersion, /DNumericVersion, /DSourceDir, /DOutputDir and /DOutputName (package.ps1)
#endif

#define Repository "https://github.com/MiroM73/MMPdfEdit"

[Setup]
; NEVER CHANGE the AppId: it is how a later setup finds the installed program (with another one it
; would install a second copy), and src\installed.rs and the winget manifest use it too.
AppId={{F90F1130-1D01-4196-921A-75ABAEAA756C}
AppName=MM PdfEdit
AppVersion={#AppVersion}
AppVerName=MM PdfEdit {#AppVersion}
AppPublisher=MiroM73
AppPublisherURL={#Repository}
AppSupportURL={#Repository}/issues
AppUpdatesURL={#Repository}/releases
VersionInfoVersion={#NumericVersion}
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\MM PdfEdit
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; Held by every process of the program, the PDFium helpers too: setup and uninstaller ask the user
; to close it and wait. Nothing is ever ended by force (unsaved work).
AppMutex=MMPdfEdit.Running
; For a copy without the mutex in the chosen folder: Restart Manager asks it to close (not "force").
CloseApplications=yes
RestartApplications=no
UninstallDisplayName=MM PdfEdit
UninstallDisplayIcon={app}\mmpdfedit.exe
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
#ifdef IconFile
SetupIconFile={#IconFile}
#endif
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "slovak"; MessagesFile: "compiler:Languages\Slovak.isl"

[Messages]
english.SetupAppRunningError=MM PdfEdit is running.%n%nSave your work, close all its windows and click OK. Click Cancel to exit.
english.UninstallAppRunningError=MM PdfEdit is running.%n%nSave your work, close all its windows and click OK. Click Cancel to exit.
slovak.SetupAppRunningError=MM PdfEdit je spustený.%n%nUlož si prácu, zavri všetky jeho okná a klikni na OK. Tlačidlom Zrušiť inštaláciu ukončíš.
slovak.UninstallAppRunningError=MM PdfEdit je spustený.%n%nUlož si prácu, zavri všetky jeho okná a klikni na OK. Tlačidlom Zrušiť odinštalovanie ukončíš.

[CustomMessages]
english.LangCode=en
english.Associate=Open .pdf files with MM PdfEdit
english.FileTypes=File types:
english.AssocFailed=MM PdfEdit is installed, but it could not be registered for .pdf files. You can try again in the program: Help → Default app for PDF files.
english.PortableFolder=The folder %1 holds a portable copy of MM PdfEdit (portable.txt or data\config.json). Choose another folder: the setup does not install over a portable copy.
english.Downgrade=Version %1 of MM PdfEdit is installed, which is newer than version %2 of this setup.%n%nInstall the older version anyway?
english.DowngradeRefused=Nothing was changed: the newer version %1 stays installed.
english.RemoveData=Remove your MM PdfEdit settings too?%n%nThis deletes %1 (settings, recent files, stamps, saved signatures, logs and unsaved documents kept for recovery) and the temporary copies of documents. Other copies of MM PdfEdit of your account that are not portable use the same settings.
slovak.LangCode=sk
slovak.Associate=Otvárať súbory .pdf programom MM PdfEdit
slovak.FileTypes=Typy súborov:
slovak.AssocFailed=MM PdfEdit je nainštalovaný, ale nepodarilo sa ho zaregistrovať pre súbory .pdf. Skús to znova v programe: Pomocník → Predvolená aplikácia pre PDF.
slovak.PortableFolder=V priečinku %1 je prenosná kópia MM PdfEdit (portable.txt alebo data\config.json). Vyber iný priečinok: inštalátor neinštaluje cez prenosnú kópiu.
slovak.Downgrade=Nainštalovaná je verzia %1 programu MM PdfEdit, ktorá je novšia než verzia %2 tohto inštalátora.%n%nNainštalovať aj tak staršiu verziu?
slovak.DowngradeRefused=Nič sa nezmenilo: zostáva nainštalovaná novšia verzia %1.
slovak.RemoveData=Odstrániť aj tvoje nastavenia MM PdfEdit?%n%nZmaže sa %1 (nastavenia, nedávne súbory, pečiatky, uložené podpisy, záznamy a neuložené dokumenty odložené na obnovu) a dočasné kópie dokumentov. Rovnaké nastavenia používajú aj ostatné neprenosné kópie MM PdfEdit v tvojom účte.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associate"; Description: "{cm:Associate}"; GroupDescription: "{cm:FileTypes}"; Flags: unchecked

[Files]
; Exactly the content of the release ZIP. `ignoreversion`: the exe and pdfium.dll must always match,
; also when an older version is installed on purpose. Never portable.txt or data\.
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\MM PdfEdit"; Filename: "{app}\mmpdfedit.exe"
Name: "{autodesktop}\MM PdfEdit"; Filename: "{app}\mmpdfedit.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\mmpdfedit.exe"; Description: "{cm:LaunchProgram,MM PdfEdit}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Removes the registration for .pdf files (from the task above or made in the program), only when
; it starts this copy. The registry keys are written and removed by src\fileassoc.rs alone.
Filename: "{app}\mmpdfedit.exe"; Parameters: "--unregister-files"; Flags: runhidden; RunOnceId: "UnregisterFiles"

[UninstallDelete]
; What the updater of the program leaves next to the exe.
Type: files; Name: "{app}\mmpdfedit.exe.old-*"
Type: files; Name: "{app}\pdfium.dll.old-*"
Type: files; Name: "{app}\mmpdfedit.exe.new"
Type: files; Name: "{app}\pdfium.dll.new"
Type: files; Name: "{app}\.mmpdfedit-update-probe"

[Code]
function IsPortableFolder(Dir: String): Boolean;
begin
  Result := FileExists(AddBackslash(Dir) + 'portable.txt') or
    FileExists(AddBackslash(Dir) + 'data\config.json');
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpSelectDir) and IsPortableFolder(WizardDirValue) then
  begin
    SuppressibleMsgBox(FmtMessage(CustomMessage('PortableFolder'), [WizardDirValue]),
      mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

{ The last check before files are written; also for the folder of an upgrade and for /DIR=. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Installed, Offered: Int64;
begin
  Result := '';
  if IsPortableFolder(ExpandConstant('{app}')) then
  begin
    Result := FmtMessage(CustomMessage('PortableFolder'), [ExpandConstant('{app}')]);
    exit;
  end;
  { The exe, not the registry: the program may have updated itself since the last setup. }
  if GetPackedVersion(ExpandConstant('{app}\mmpdfedit.exe'), Installed) and
    StrToVersion('{#NumericVersion}', Offered) and
    (ComparePackedVersion(Installed, Offered) > 0) then
  begin
    if SuppressibleMsgBox(
      FmtMessage(CustomMessage('Downgrade'), [VersionToStr(Installed), '{#AppVersion}']),
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) <> IDYES then
      Result := FmtMessage(CustomMessage('DowngradeRefused'), [VersionToStr(Installed)]);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('associate') then
  begin
    if not Exec(ExpandConstant('{app}\mmpdfedit.exe'),
      '--register-files --lang ' + CustomMessage('LangCode'), '', SW_HIDE,
      ewWaitUntilTerminated, Code) or (Code <> 0) then
      SuppressibleMsgBox(CustomMessage('AssocFailed'), mbError, MB_OK, IDOK);
  end;
end;

{ Removes the files updates have added (update-files.txt, written by src\update.rs): only inside
  lang\ and licenses\, and their folders only when empty. }
procedure RemoveUpdateFiles;
var
  Lines: TArrayOfString;
  App, Name, Dir: String;
  I: Integer;
begin
  App := ExpandConstant('{app}');
  if not LoadStringsFromFile(App + '\update-files.txt', Lines) then
    exit;
  for I := 0 to GetArrayLength(Lines) - 1 do
  begin
    Name := Lines[I];
    if ((Pos('lang\', Lowercase(Name)) = 1) or (Pos('licenses\', Lowercase(Name)) = 1)) and
      (Pos('..', Name) = 0) and (Pos(':', Name) = 0) then
    begin
      DeleteFile(App + '\' + Name);
      Dir := ExtractFileDir(App + '\' + Name);
      while (Length(Dir) > Length(App)) and RemoveDir(Dir) do
        Dir := ExtractFileDir(Dir);
    end;
  end;
  DeleteFile(App + '\update-files.txt');
  RemoveDir(App);
end;

{ The settings are the user's: removed only after a "yes" (the default is "no"), never silently. }
procedure RemoveUserData;
var
  Data, Temp: String;
begin
  Data := ExpandConstant('{userappdata}\MMPdfEdit');
  Temp := '';
  if GetEnv('TEMP') <> '' then
    Temp := AddBackslash(GetEnv('TEMP')) + 'MMPdfEdit';
  if UninstallSilent or not (DirExists(Data) or ((Temp <> '') and DirExists(Temp))) then
    exit;
  if MsgBox(FmtMessage(CustomMessage('RemoveData'), [Data]), mbConfirmation,
    MB_YESNO or MB_DEFBUTTON2) = IDYES then
  begin
    DelTree(Data, True, True, True);
    if Temp <> '' then
      DelTree(Temp, True, True, True);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveUpdateFiles;
    RemoveUserData;
  end;
end;
