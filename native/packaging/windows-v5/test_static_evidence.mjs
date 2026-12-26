import { verifyStaticPackageEvidence } from "./verify_static_evidence.mjs";

// No files, subprocess, MSI, external package or account data in these cases.
export function runCases(verify = verifyStaticPackageEvidence) {
  const desktop = ["ComGu5Desktop.exe", 101, "a".repeat(64), "amd64", "pe32+"];
  const cuaDriver = ["comgu-cua-driver.exe", 202, "b".repeat(64), "amd64", "pe32+"];
  const code = "{AFE249E0-A551-445A-8EF2-FF5C097B4342}";
  const build = () => ({ productCode: code, version: "5.0.4", payloads: [desktop.slice(), cuaDriver.slice(),
      ["provider/tunnel-client.exe", 21031936, "6649169733686805ca16cccd91774594d0c017fd729c37ad4ce1cd18323d9ae8", "amd64", "pe32+"],
      ["provider/cloudflared.exe", 39072256, "c8405b5b4b92d2529202aeca634a3aa6ecdaa231f42238293e4a8a755bd6c1ff", "amd64", "pe32+"],
      ["provider/cloudflared-manifest.json", 1038, "149c1b5c0095ffab41c3986d620ca18c35373e05c5b6ca0bea88ac19f6d4a7a5", "none", "data"],
      ["provider/openai-provider-notices.txt", 257318, "8f98d21709c814d1ad8ef8dbd68dae9cc2927f5078bd12f80a957ec102d48854", "none", "data"],
    ] });
  const snapshot = () => ({
    summary: ["x64;1033", 10],
    tables: [
      "Property", "Directory", "Feature", "FeatureComponents", "Component", "File", "Registry", "Media",
      "RemoveFile", "Upgrade", "LaunchCondition", "Shortcut", "Icon", "Dialog", "Control", "ControlEvent", "EventMapping", "ListBox",
    ],
    properties: [
      ["ARPPRODUCTICON", "V5AppIcon.ico"],
      ["ProductName", "ComGu 5"], ["Manufacturer", "ComGu"], ["ProductCode", code],
      ["ProductVersion", "5.0.4"], ["ProductLanguage", "1033"],
      ["UpgradeCode", "{710B4979-2448-49B2-80FB-CC89287DA7C6}"],
      ["SecureCustomProperties", "WIX_DOWNGRADE_DETECTED;WIX_UPGRADE_DETECTED"],
    ],
    upgrade: [
      ["{710B4979-2448-49B2-80FB-CC89287DA7C6}", null, "5.0.4", null, 1, null, "WIX_UPGRADE_DETECTED"],
      ["{710B4979-2448-49B2-80FB-CC89287DA7C6}", "5.0.4", null, null, 2, null, "WIX_DOWNGRADE_DETECTED"],
    ],
    launchConditions: [
      ["NOT WIX_DOWNGRADE_DETECTED", "A newer version of [ProductName] is already installed."],
    ],
    directories: [
      ["TARGETDIR", "", "SourceDir"], ["LocalAppDataFolder", "TARGETDIR", "."],
      ["V5InstallDir", "LocalAppDataFolder", "C5NATIVE|ComGu5NativeProgram"],
      ["V5ProviderDir", "V5InstallDir", "provider"],
      ["ProgramMenuFolder", "TARGETDIR", "."],
    ],
    features: [["V5Product", "", 1, 8]],
    featureComponents: [["V5Product", "V5DesktopComponent"], ["V5Product", "V5CuaDriverComponent"], ["V5Product", "V5TunnelClientComponent"], ["V5Product", "V5CloudflaredComponent"], ["V5Product", "V5CloudflaredManifestComponent"], ["V5Product", "V5ProviderNoticesComponent"], ["V5Product", "V5StartMenuComponent"]],
    components: [
      ["V5DesktopComponent", "{D1A6E376-2498-4977-99B0-D052B137ED9F}", "V5InstallDir", 260, "V5DesktopMarker"],
      ["V5CuaDriverComponent", "{E20518CA-2C00-4378-83D0-1F8FD4ABC27C}", "V5InstallDir", 260, "V5CuaDriverMarker"],
      ["V5TunnelClientComponent", "{3FC93AFC-0C52-531B-96F7-4C062E32BD98}", "V5ProviderDir", 260, "V5TunnelClientMarker"],
      ["V5CloudflaredComponent", "{1F1868D5-16F7-5F07-9A39-EE0537CEBACC}", "V5ProviderDir", 260, "V5CloudflaredMarker"],
      ["V5CloudflaredManifestComponent", "{AAF2DEA6-0C27-50F5-80BD-78B9A787236C}", "V5ProviderDir", 260, "V5CloudflaredManifestMarker"],
      ["V5ProviderNoticesComponent", "{7FCEF44B-C2F5-5C24-990C-E4F662025CCF}", "V5ProviderDir", 260, "V5ProviderNoticesMarker"],
      ["V5StartMenuComponent", "{A793CBBC-CE69-43D1-A99A-5371B4C99C37}", "ProgramMenuFolder", 260, "V5StartMenuMarker"],
    ],
    files: [
      ["V5DesktopExe", "V5DesktopComponent", "C5HOME.EXE|ComGu5Desktop.exe", 101, 0x4200, 1],
      ["V5CuaDriverExe", "V5CuaDriverComponent", "C5CUA.EXE|comgu-cua-driver.exe", 202, 0x4200, 2],
      ["V5TunnelClientExe", "V5TunnelClientComponent", "C5TUN.EXE|tunnel-client.exe", 21031936, 0x4200, 3],
      ["V5CloudflaredExe", "V5CloudflaredComponent", "C5CFL.EXE|cloudflared.exe", 39072256, 0x4200, 4],
      ["V5CloudflaredManifest", "V5CloudflaredManifestComponent", "C5CFLM.JSN|cloudflared-manifest.json", 1038, 0x4200, 5],
      ["V5ProviderNotices", "V5ProviderNoticesComponent", "C5NOTIC.TXT|openai-provider-notices.txt", 257318, 0x4200, 6],
    ],
    registry: [
      ["V5DesktopMarker", 1, "Software\\ComGu5Native\\Installer", "DesktopBinary", "#1", "V5DesktopComponent"],
      ["V5CuaDriverMarker", 1, "Software\\ComGu5Native\\Installer", "CuaDriverBinary", "#1", "V5CuaDriverComponent"],
      ["V5TunnelClientMarker", 1, "Software\\ComGu5Native\\Installer", "TunnelClientBinary", "#1", "V5TunnelClientComponent"],
      ["V5CloudflaredMarker", 1, "Software\\ComGu5Native\\Installer", "CloudflaredBinary", "#1", "V5CloudflaredComponent"],
      ["V5CloudflaredManifestMarker", 1, "Software\\ComGu5Native\\Installer", "CloudflaredManifest", "#1", "V5CloudflaredManifestComponent"],
      ["V5ProviderNoticesMarker", 1, "Software\\ComGu5Native\\Installer", "ProviderNotices", "#1", "V5ProviderNoticesComponent"],
      ["V5StartMenuMarker", 1, "Software\\ComGu5Native\\Installer", "StartMenuShortcut", "#1", "V5StartMenuComponent"],
    ],
    // HKCU marker is package metadata, not runtime setup or autorun.
    shortcuts: [
      ["V5StartMenuShortcut", "ProgramMenuFolder", "C5START|ComGu 5", "V5StartMenuComponent", "[#V5DesktopExe]", null, "Open ComGu 5 Desktop", null, null, null, 1, "V5InstallDir", null, null, null, null],
    ],
    icons: [
      ["V5AppIcon.ico", 131384, "2a791f66eb377226590d89df175420ef63e5b96e7cdd8caf45ab59692728f718"],
    ],
    dialogs: [
      ["V5InstallDlg", 50, 50, 320, 155, 7, "ComGu 5 Setup", "Install", "Install", "Cancel"],
      ["V5ProgressDlg", 50, 50, 320, 155, 5, "ComGu 5 Setup", "Cancel", null, "Cancel"],
      ["V5CancelDlg", 50, 50, 240, 100, 7, "ComGu 5 Setup", "Continue", "Continue", "Continue"],
      ["V5FinishDlg", 50, 50, 320, 155, 7, "ComGu 5 Setup", "Finish", "Finish", "Finish"],
    ],
    controls: [
      ["V5InstallDlg", "Message", "Text", 20, 20, 280, 75, 3, null, "Install ComGu 5 for your Windows account. Your ComGu 4 installation and its data will not be changed.", null, null],
      ["V5InstallDlg", "Install", "PushButton", 180, 125, 60, 18, 3, null, "Install", "Cancel", null],
      ["V5InstallDlg", "Cancel", "PushButton", 245, 125, 60, 18, 3, null, "Cancel", "Install", null],
      ["V5ProgressDlg", "Message", "Text", 20, 20, 280, 35, 3, null, "Installing ComGu 5. Please wait while Windows Installer completes setup.", null, null],
      ["V5ProgressDlg", "Progress", "ProgressBar", 20, 65, 280, 12, 1, null, null, null, null],
      ["V5ProgressDlg", "Cancel", "PushButton", 245, 125, 60, 18, 3, null, "Cancel", null, null],
      ["V5CancelDlg", "Message", "Text", 15, 15, 210, 35, 3, null, "Cancel installation?", null, null],
      ["V5CancelDlg", "Continue", "PushButton", 95, 70, 60, 18, 3, null, "Continue", "Cancel", null],
      ["V5CancelDlg", "Cancel", "PushButton", 160, 70, 60, 18, 3, null, "Cancel", "Continue", null],
      ["V5FinishDlg", "Message", "Text", 20, 20, 280, 75, 3, null, "ComGu 5 was installed successfully. Select Finish, then open ComGu 5 from the Start menu to configure your connections.", null, null],
      ["V5FinishDlg", "Finish", "PushButton", 245, 125, 60, 18, 3, null, "Finish", null, null],
    ],
    controlEvents: [
      ["V5InstallDlg", "Install", "EndDialog", "Return", "1", 1],
      ["V5InstallDlg", "Cancel", "EndDialog", "Exit", "1", 1],
      ["V5ProgressDlg", "Cancel", "SpawnDialog", "V5CancelDlg", "1", 1],
      ["V5CancelDlg", "Continue", "EndDialog", "Return", "1", 1],
      ["V5CancelDlg", "Cancel", "EndDialog", "Exit", "1", 1],
      ["V5FinishDlg", "Finish", "EndDialog", "Return", "1", 1],
    ],
    eventMappings: [
      ["V5ProgressDlg", "Progress", "SetProgress", "Progress"],
    ],
    listBoxes: [],
    media: [[1, 1, "#ComGu5Desktop.cab"], [2, 2, "#ComGu5CuaDriver.cab"], [3, 3, "#ComGu5TunnelClient.cab"], [4, 4, "#ComGu5Cloudflared.cab"], [5, 5, "#ComGu5CloudflaredManifest.cab"], [6, 6, "#ComGu5ProviderNotices.cab"]],
    removeFiles: [["V5EmptyBinaryDirectory", "V5DesktopComponent", null, "V5InstallDir", 2], ["V5EmptyProviderDirectory", "V5TunnelClientComponent", null, "V5ProviderDir", 2]],
    members: [
      ["ComGu5Desktop.cab", "V5DesktopExe", 101, "a".repeat(64)],
      ["ComGu5CuaDriver.cab", "V5CuaDriverExe", 202, "b".repeat(64)],
      ["ComGu5TunnelClient.cab", "V5TunnelClientExe", 21031936, "6649169733686805ca16cccd91774594d0c017fd729c37ad4ce1cd18323d9ae8"],
      ["ComGu5Cloudflared.cab", "V5CloudflaredExe", 39072256, "c8405b5b4b92d2529202aeca634a3aa6ecdaa231f42238293e4a8a755bd6c1ff"],
      ["ComGu5CloudflaredManifest.cab", "V5CloudflaredManifest", 1038, "149c1b5c0095ffab41c3986d620ca18c35373e05c5b6ca0bea88ac19f6d4a7a5"],
      ["ComGu5ProviderNotices.cab", "V5ProviderNotices", 257318, "8f98d21709c814d1ad8ef8dbd68dae9cc2927f5078bd12f80a957ec102d48854"],
    ],
  });
  const passed = [];
  function success(name, modify = () => {}) {
    const a = build(), b = snapshot();
    modify(a, b);
    const result = verify(a, b);
    if (result !== undefined) throw Error(name + ": should not mint any packaging or launch authority");
    passed.push(name);
  }
  function failure(name, modify, phase) {
    const a = build(), b = snapshot();
    modify(a, b);
    try {
      verify(a, b);
    } catch (error) {
      if (error instanceof TypeError && error.message === "MSI evidence refused: " + phase) {
        passed.push(name);
        return;
      }
      throw error;
    }
    throw Error(name + ": invalid evidence accepted");
  }
  success("exact six payloads");
  success("row order is not member ownership", (a, b) => {
    a.payloads.reverse();
    for (const key of Object.keys(b)) if (key !== "summary") b[key].reverse();
  });
  failure("Preview product identity cannot pass", (_a, b) => {
    b.properties.find(row => row[0] === "UpgradeCode")[1] = "{C0E1D22D-A27D-4B43-83E7-C21863C61BD6}";
  }, "product");
  failure("version must be canonical complete text", (a, b) => {
    a.version += "\n";
    b.properties.find(row => row[0] === "ProductVersion")[1] = a.version;
  }, "build identity");
  failure("v4 product identity cannot be selected", (a) => {
    a.productCode = "{9015B47F-B2D6-5AD6-97A3-D1B4A5E93850}";
  }, "build identity");
  failure("retired Core component identity cannot be selected", (a) => {
    a.productCode = "{0AA74958-F548-4683-A7AA-F70ECA6A6F9A}";
  }, "build identity");
  failure("an EXE for the wrong machine cannot pass", (a) => { a.payloads[0][3] = "arm64"; }, "build payloads");
  failure("the retired Core payload cannot pass", (a) => {
    a.payloads.push(["ComGu5Core.exe", 303, "c".repeat(64), "amd64", "pe32+"]);
  }, "build payloads");
  failure("duplicate payload rows refused", (a) => { a.payloads.push(a.payloads[0].slice()); }, "build payloads");
  failure("missing CUA driver payload refused", (a) => { a.payloads.splice(1, 1); }, "build payloads");
  failure("missing CUA driver payload row refused", (a) => { a.payloads[1][0] = "ComGu5Core.exe"; }, "build payloads");
  failure("duplicate payload SHA refused", (a) => { a.payloads[1][2] = "a".repeat(64); }, "build payloads");
  failure("system-context installer refused", (_a, b) => { b.properties.push(["ALLUSERS", "1"]); }, "product");
  failure("extra sparse table receipt refused", (_a, b) => { b.tables.length += 1; }, "tables");
  failure("missing linker-generated ListBox table refused", (_a, b) => {
    b.tables = b.tables.filter(name => name !== "ListBox");
  }, "tables");
  failure("list box rows not authored by this MSI refused", (_a, b) => {
    b.listBoxes.push(["PROPERTY", 1, "value", "text"]);
  }, "installer empty ListBox");
  failure("missing ListBox row evidence refused", (_a, b) => { delete b.listBoxes; }, "shape");
  failure("property control characters refused", (_a, b) => { b.properties.push(["EXTRA", "Value\n"]); }, "product");
  failure("unexpected MSI behavior tables refused", (_a, b) => { b.tables.push("MoveFiles"); }, "tables");
  failure("different installed root refused", (_a, b) => { b.directories[2][2] = "ComGu"; }, "directories");
  failure("advertised feature refused", (_a, b) => { b.features[0][3] = 0; }, "features");
  failure("placement-override property refused", (_a, b) => {
    b.properties.push(["V5InstallDir", "X:\\Other"]);
  }, "product");
  failure("shared ancestor cleanup refused", (_a, b) => {
    b.removeFiles[0][3] = "LocalAppDataFolder";
  }, "owned empty-leaf uninstall");
  failure("nonempty file deletion instruction refused", (_a, b) => {
    b.removeFiles[0][2] = "ComGu5Desktop.exe";
  }, "owned empty-leaf uninstall");
  failure("install-time cleanup refused", (_a, b) => {
    b.removeFiles[0][4] = 1;
  }, "owned empty-leaf uninstall");
  failure("blank file field is not SQL NULL", (_a, b) => {
    b.removeFiles[0][2] = "";
  }, "owned empty-leaf uninstall");
  failure("extra uninstall instruction refused", (_a, b) => {
    b.removeFiles.push(b.removeFiles[0].slice());
  }, "owned empty-leaf uninstall");
  failure("compression independence from summary required", (_a, b) => {
    b.files[0][4] = 0x0200;
  }, "files");
  failure("failed copy must not be ignorable", (_a, b) => {
    b.files[0][4] = 0x4000;
  }, "files");
  failure("component not linked to feature refused", (_a, b) => { b.featureComponents.pop(); }, "feature components");
  failure("missing CUA driver component refused", (_a, b) => { b.components.splice(1, 1); }, "components");
  failure("CUA driver component GUID cannot be reused", (_a, b) => {
    b.components[1][1] = b.components[0][1];
  }, "components");
  failure("file keypaths do not stand for HKCU", (_a, b) => { b.components[0][4] = "V5DesktopExe"; }, "components");
  failure("CUA driver keypath must be its registry marker", (_a, b) => {
    b.components[1][4] = "V5CuaDriverExe";
  }, "components");
  failure("legacy registry namespace refused", (_a, b) => { b.registry[0][2] = "Software\\ComGu"; }, "registry");
  failure("CUA driver marker value mismatch refused", (_a, b) => {
    b.registry[1][3] = "DesktopBinary";
  }, "registry");
  failure("source alias in a long-name row refused", (_a, b) => { b.files[0][2] = "..|ComGu5Desktop.exe"; }, "files");
  failure("CUA driver alias mismatch refused", (_a, b) => {
    b.files[1][2] = "C5HOME.EXE|comgu-cua-driver.exe";
  }, "files");
  failure("unordered media sequence implies different package", (_a, b) => { b.media[0][1] = 3; }, "media");
  failure("CUA driver media sequence mismatch refused", (_a, b) => { b.media[1][1] = 1; }, "media");
  failure("cross-cab member refused", (_a, b) => { b.members[0][1] = "V5CoreExe"; }, "cabinet members");
  failure("additional cabinet member refused", (_a, b) => { b.members.push(b.members[0].slice()); }, "cabinet members");
  failure("missing CUA driver cabinet member refused", (_a, b) => { b.members.splice(1, 1); }, "cabinet members");
  failure("different staged SHA refused", (_a, b) => { b.members[0][3] = "c".repeat(64); }, "cabinet members");
  failure("binding field is required", (_a, b) => { delete b.media; }, "shape");
  success("major upgrade replaces older ComGu 5 and blocks downgrades");
  failure("upgrade row with another upgrade code refused", (_a, b) => {
    b.upgrade[0][0] = "{C0E1D22D-A27D-4B43-83E7-C21863C61BD6}";
  }, "major upgrade");
  failure("upgrade range must end at the product version", (_a, b) => {
    b.upgrade[0][2] = "5.0.4";
  }, "major upgrade");
  failure("upgrade row must migrate features", (_a, b) => { b.upgrade[0][4] = 0; }, "major upgrade");
  failure("downgrade detection must start at the product version", (_a, b) => {
    b.upgrade[1][1] = "5.0.0";
  }, "major upgrade");
  failure("downgrade detection must stay only-detect", (_a, b) => { b.upgrade[1][4] = 0; }, "major upgrade");
  failure("downgrade detection cannot remove the newer product", (_a, b) => {
    b.upgrade[1][5] = "REMOVE";
  }, "major upgrade");
  failure("extra upgrade row refused", (_a, b) => { b.upgrade.push(b.upgrade[0].slice()); }, "major upgrade");
  failure("missing downgrade launch condition refused", (_a, b) => { b.launchConditions.pop(); }, "major upgrade");
  failure("weakened downgrade launch condition refused", (_a, b) => {
    b.launchConditions[0][0] = "1";
  }, "major upgrade");
  failure("downgrade message must stay explicit", (_a, b) => {
    b.launchConditions[0][1] = "Older version";
  }, "major upgrade");
  failure("secure custom properties must carry both upgrade properties", (_a, b) => {
    b.properties.find(row => row[0] === "SecureCustomProperties")[1] = "WIX_UPGRADE_DETECTED";
  }, "product");
  failure("missing secure custom properties refused", (_a, b) => {
    b.properties = b.properties.filter(row => row[0] !== "SecureCustomProperties");
  }, "product");
  failure("custom action table refused", (_a, b) => { b.tables.push("CustomAction"); }, "tables");
  failure("upgrade table is required", (_a, b) => {
    b.tables = b.tables.filter(name => name !== "Upgrade");
  }, "tables");
  failure("launch condition table is required", (_a, b) => {
    b.tables = b.tables.filter(name => name !== "LaunchCondition");
  }, "tables");
  failure("start menu target must be the exact desktop EXE", (_a,b) => {
    b.shortcuts[0][4] = "[#V5CuaDriverExe]";
  }, "start menu shortcut");
  failure("start menu cannot supply arguments", (_a,b) => { b.shortcuts[0][5] = "--start"; }, "start menu shortcut");
  failure("cannot replace another app icon", (_a,b) => { b.icons[0][2] = "a".repeat(64); }, "ARP icon");
  failure("finish must not launch a process", (_a,b) => {
    b.controlEvents.find(row => row[0] === "V5FinishDlg")[2] = "DoAction";
  }, "installer control events");
  failure("an extra UI control is refused", (_a,b) => { b.controls.push(b.controls[0]); }, "installer controls");
  failure("no extra progress event", (_a,b) => { b.eventMappings[0][2] = "DoAction"; }, "installer progress");
  failure("no extra dialog", (_a,b) => { b.dialogs.push(b.dialogs[0]); }, "installer dialogs");
  failure("missing provider notice payload refused", a => { a.payloads.pop(); }, "build payloads");
  failure("provider EXE must be AMD64", a => { a.payloads[2][3] = "arm64"; }, "build payloads");
  failure("provider notice cannot masquerade as executable", a => { a.payloads[5][3] = "amd64"; a.payloads[5][4] = "pe32+"; }, "build payloads");
  failure("provider leaf cannot escape package directory", (_a, b) => { b.components[2][2] = "V5InstallDir"; }, "components");
  failure("provider notice hash mismatch refused", (_a,b) => { b.members[5][3] = "0".repeat(64); }, "cabinet members");
  failure("pinned provider digest cannot be substituted even with matching CAB", (a,b) => {
    a.payloads[3][2] = "0".repeat(64); b.members[3][3] = a.payloads[3][2];
  }, "build payloads");
  return passed;
}
