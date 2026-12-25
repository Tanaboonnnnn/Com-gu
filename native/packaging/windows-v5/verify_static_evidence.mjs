// Validate bounded, normalized facts observed by a separately qualified build reader.
// This module neither opens nor authorizes a package, install, launch or publication.
const UPGRADE_CODE = "{710B4979-2448-49B2-80FB-CC89287DA7C6}";
const INSTALL_DIR = "V5InstallDir";
const MARKER_KEY = "Software\\ComGu5Native\\Installer";
const FEATURE = "V5Product";
const REQUIRED_TABLES = [
  "Component", "Directory", "Feature", "FeatureComponents", "File", "LaunchCondition", "Media", "Property",
  "Registry", "RemoveFile", "Upgrade", "Shortcut", "Icon", "Dialog", "Control", "ControlEvent", "EventMapping", "ListBox",
];
const PRODUCT_PROPERTIES = [
  "ALLUSERS", "ARPPRODUCTICON", "Manufacturer", "ProductCode", "ProductLanguage", "ProductName", "ProductVersion",
  "SecureCustomProperties", "UpgradeCode",
];
const UPGRADE_PROPERTIES = "WIX_DOWNGRADE_DETECTED;WIX_UPGRADE_DETECTED";
const DOWNGRADE_MESSAGE = "A newer version of [ProductName] is already installed.";
const FILE_COMPRESSED_VITAL = 0x4000 | 0x0200;
const OPTIONAL_TABLES = [
  "ActionText", "AdminExecuteSequence", "AdminUISequence", "AdvtExecuteSequence", "Error",
  "InstallExecuteSequence", "InstallUISequence", "MsiFileHash", "UIText", "_Validation",
];
const ROLES = [
  {
    file: "ComGu5Desktop.exe", alias: "C5HOME.EXE", key: "V5DesktopExe", disk: 1,
    cabinet: "ComGu5Desktop.cab", component: "V5DesktopComponent",
    guid: "{D1A6E376-2498-4977-99B0-D052B137ED9F}", marker: "V5DesktopMarker",
    value: "DesktopBinary",
  },
  {
    file: "comgu-cua-driver.exe", alias: "C5CUA.EXE", key: "V5CuaDriverExe", disk: 2,
    cabinet: "ComGu5CuaDriver.cab", component: "V5CuaDriverComponent",
    guid: "{E20518CA-2C00-4378-83D0-1F8FD4ABC27C}", marker: "V5CuaDriverMarker",
    value: "CuaDriverBinary",
  },
];
const START_MENU = {
  component: "V5StartMenuComponent", guid: "{A793CBBC-CE69-43D1-A99A-5371B4C99C37}",
  marker: "V5StartMenuMarker", value: "StartMenuShortcut", directory: "ProgramMenuFolder",
};
const COMPONENTS = [...ROLES.map(role => ({ ...role, directory: INSTALL_DIR })), START_MENU];
const RESERVED_CODES = [
  UPGRADE_CODE, ...COMPONENTS.map(role => role.guid),
  "{0AA74958-F548-4683-A7AA-F70ECA6A6F9A}", // retired ComGu5Core.exe component identity
  "{9015B47F-B2D6-5AD6-97A3-D1B4A5E93850}", // v4 NSIS installer identity
  "{7D043190-01B1-47A7-ABB0-EE1FB9031452}", // Home-only rehearsal MSI ProductCode
  "{C0E1D22D-A27D-4B43-83E7-C21863C61BD6}", // Home-only rehearsal MSI UpgradeCode
  "{5E9DD852-056A-4B73-B75E-013939FE935B}", // Home-only rehearsal MSI component
];
const MAX_PE_BYTES = 128 * 1024 * 1024;
const GUID = /^\{[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}\}$/;
const SHA256 = /^[0-9a-f]{64}$/;
const TEXT = /^[ -~]{0,256}$/;
const IDENTITY = /^5\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,4})$/;

function requireEvidence(ok, phase) {
  if (!ok) throw new TypeError("MSI evidence refused: " + phase);
}

function keys(value, names) {
  if (!value || Object.getPrototypeOf(value) !== Object.prototype) return false;
  return Object.keys(value).length === names.length && names.every(key => Object.hasOwn(value, key));
}

function valueEquals(a, b) {
  return Array.isArray(a) && a.length === b.length
    && b.every((value, index) => Object.hasOwn(a, index) && a[index] === value);
}

function exactRows(observed, expected, phase) {
  requireEvidence(Array.isArray(observed) && observed.length === expected.length
    && expected.every(row => observed.some(candidate => valueEquals(candidate, row))), phase);
}

function buildPayloads(rows) {
  requireEvidence(Array.isArray(rows) && rows.length === ROLES.length, "build payloads");
  const picked = new Map();
  for (const row of rows) {
    requireEvidence(Array.isArray(row) && row.length === 5, "build payloads");
    const [file, bytes, sha, machine, kind] = row;
    requireEvidence(ROLES.some(role => role.file === file) && !picked.has(file)
      && Number.isSafeInteger(bytes) && bytes > 0 && bytes <= MAX_PE_BYTES
      && typeof sha === "string" && sha.length === 64 && SHA256.test(sha)
      && machine === "amd64" && kind === "pe32+", "build payloads");
    picked.set(file, { bytes, sha });
  }
  requireEvidence(new Set(Array.from(picked.values(), row => row.sha)).size === ROLES.length, "build payloads");
  return picked;
}

function productProperties(rows) {
  requireEvidence(Array.isArray(rows) && rows.length <= PRODUCT_PROPERTIES.length, "product");
  const properties = new Map();
  for (const row of rows) {
    requireEvidence(Array.isArray(row) && row.length === 2, "product");
    const [key, value] = row;
    requireEvidence(typeof key === "string" && PRODUCT_PROPERTIES.includes(key) && !properties.has(key)
      && typeof value === "string" && value.length <= 256 && TEXT.test(value), "product");
    properties.set(key, value);
  }
  return properties;
}

export function verifyStaticPackageEvidence(build, msi) {
  requireEvidence(keys(build, ["productCode", "version", "payloads"]) && keys(msi, [
    "summary", "tables", "properties", "upgrade", "launchConditions", "directories", "features",
    "featureComponents", "components", "files", "registry", "media", "removeFiles", "members",
    "shortcuts", "icons", "dialogs", "controls", "controlEvents", "eventMappings", "listBoxes",
  ]), "shape");
  const version = typeof build.version === "string" && build.version.length <= 11
    ? IDENTITY.exec(build.version) : null;
  requireEvidence(typeof build.productCode === "string" && build.productCode.length === 38
    && GUID.test(build.productCode) && build.productCode !== "{00000000-0000-0000-0000-000000000000}"
    && !RESERVED_CODES.includes(build.productCode) && version
    && Number(version[1]) <= 255 && Number(version[2]) <= 65535, "build identity");
  const payloads = buildPayloads(build.payloads);

  requireEvidence(valueEquals(msi.summary, ["x64;1033", 10]), "package scope");
  const tables = msi.tables;
  requireEvidence(Array.isArray(tables) && tables.length <= REQUIRED_TABLES.length + OPTIONAL_TABLES.length
    && new Set(tables).size === tables.length && REQUIRED_TABLES.every(name => tables.includes(name))
    && Array.from(tables).every(name => REQUIRED_TABLES.includes(name) || OPTIONAL_TABLES.includes(name)), "tables");
  // The pinned WiX linker emits ListBox automatically for Dialog. No authoring
  // supplies rows; verify empty data, not mere membership in the table inventory.
  exactRows(msi.listBoxes, [], "installer empty ListBox");
  const props = productProperties(msi.properties);
  requireEvidence(props.get("ProductCode") === build.productCode
    && props.get("ProductVersion") === build.version && props.get("ProductName") === "ComGu 5"
    && props.get("ProductLanguage") === "1033" && props.get("Manufacturer") === "ComGu"
    && props.get("UpgradeCode") === UPGRADE_CODE && (props.get("ALLUSERS") ?? "") === ""
    && props.get("SecureCustomProperties") === UPGRADE_PROPERTIES
    && props.get("ARPPRODUCTICON") === "V5AppIcon.ico", "product");
  // Major upgrade: every older ComGu 5 (same UpgradeCode) is removed and replaced; the same or a
  // newer version is only detected and blocked by the launch condition. No downgrade is allowed.
  exactRows(msi.upgrade, [
    [UPGRADE_CODE, null, build.version, null, 1, null, "WIX_UPGRADE_DETECTED"],
    [UPGRADE_CODE, build.version, null, null, 2, null, "WIX_DOWNGRADE_DETECTED"],
  ], "major upgrade");
  exactRows(msi.launchConditions, [
    ["NOT WIX_DOWNGRADE_DETECTED", DOWNGRADE_MESSAGE],
  ], "major upgrade");
  exactRows(msi.directories, [
    ["TARGETDIR", "", "SourceDir"], ["LocalAppDataFolder", "TARGETDIR", "."],
    [INSTALL_DIR, "LocalAppDataFolder", "C5NATIVE|ComGu5NativeProgram"],
    ["ProgramMenuFolder", "TARGETDIR", "."],
  ], "directories");
  exactRows(msi.features, [[FEATURE, "", 1, 8]], "features");
  exactRows(msi.featureComponents, COMPONENTS.map(role => [FEATURE, role.component]), "feature components");
  // 260 is the Win64 bit plus RegistryKeyPath, not a file key path or a permanent component.
  exactRows(msi.components, COMPONENTS.map(role => [
    role.component, role.guid, role.directory, 260, role.marker,
  ]), "components");
  exactRows(msi.files, ROLES.map(role => [
    role.key, role.component, role.alias + "|" + role.file,
    payloads.get(role.file).bytes, FILE_COMPRESSED_VITAL, role.disk,
  ]), "files");
  exactRows(msi.registry, COMPONENTS.map(role => [
    role.marker, 1, MARKER_KEY, role.value, "#1", role.component,
  ]), "registry");
  exactRows(msi.media, ROLES.map(role => [role.disk, role.disk, "#" + role.cabinet]), "media");
  exactRows(msi.shortcuts, [
    ["V5StartMenuShortcut", "ProgramMenuFolder", "C5START|ComGu 5", "V5StartMenuComponent", "[#V5DesktopExe]", null, "Open ComGu 5 Desktop", null, null, null, 1, "V5InstallDir", null, null, null, null],
  ], "start menu shortcut");
  exactRows(msi.icons, [
    ["V5AppIcon.ico", 53397, "7f9365a5f2fd8b4e1e198b32b40c84f0767d71a6d832b96a95b5e83bbbf7b20a"],
  ], "ARP icon");
  exactRows(msi.dialogs, [
    ["V5InstallDlg", 50, 50, 320, 155, 7, "ComGu 5 Setup", "Install", "Install", "Cancel"],
    ["V5ProgressDlg", 50, 50, 320, 155, 5, "ComGu 5 Setup", "Cancel", null, "Cancel"],
    ["V5CancelDlg", 50, 50, 240, 100, 7, "ComGu 5 Setup", "Continue", "Continue", "Continue"],
    ["V5FinishDlg", 50, 50, 320, 155, 7, "ComGu 5 Setup", "Finish", "Finish", "Finish"],
  ], "installer dialogs");
  exactRows(msi.controls, [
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
  ], "installer controls");
  exactRows(msi.controlEvents, [
    ["V5InstallDlg", "Install", "EndDialog", "Return", "1", 1],
    ["V5InstallDlg", "Cancel", "EndDialog", "Exit", "1", 1],
    ["V5ProgressDlg", "Cancel", "SpawnDialog", "V5CancelDlg", "1", 1],
    ["V5CancelDlg", "Continue", "EndDialog", "Return", "1", 1],
    ["V5CancelDlg", "Cancel", "EndDialog", "Exit", "1", 1],
    ["V5FinishDlg", "Finish", "EndDialog", "Return", "1", 1],
  ], "installer control events");
  exactRows(msi.eventMappings, [
    ["V5ProgressDlg", "Progress", "SetProgress", "Progress"],
  ], "installer progress");
  // A genuine SQL NULL FileName restricts this row to the empty owned leaf only.
  exactRows(msi.removeFiles, [
    ["V5EmptyBinaryDirectory", "V5DesktopComponent", null, INSTALL_DIR, 2],
  ], "owned empty-leaf uninstall");
  exactRows(msi.members, ROLES.map(role => [
    role.cabinet, role.key, payloads.get(role.file).bytes, payloads.get(role.file).sha,
  ]), "cabinet members");
}
