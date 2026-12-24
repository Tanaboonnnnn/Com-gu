import { verifyStaticPackageEvidence } from "./verify_static_evidence.mjs";

// No files, subprocess, MSI, external package or account data in these cases.
export function runCases(verify = verifyStaticPackageEvidence) {
  const desktop = ["ComGu5Desktop.exe", 101, "a".repeat(64), "amd64", "pe32+"];
  const cuaDriver = ["comgu-cua-driver.exe", 202, "b".repeat(64), "amd64", "pe32+"];
  const code = "{AFE249E0-A551-445A-8EF2-FF5C097B4342}";
  const build = () => ({ productCode: code, version: "5.0.1", payloads: [desktop.slice(), cuaDriver.slice()] });
  const snapshot = () => ({
    summary: ["x64;1033", 10],
    tables: [
      "Property", "Directory", "Feature", "FeatureComponents", "Component", "File", "Registry", "Media",
      "RemoveFile", "Upgrade", "LaunchCondition",
    ],
    properties: [
      ["ProductName", "ComGu 5"], ["Manufacturer", "ComGu"], ["ProductCode", code],
      ["ProductVersion", "5.0.1"], ["ProductLanguage", "1033"],
      ["UpgradeCode", "{710B4979-2448-49B2-80FB-CC89287DA7C6}"],
      ["SecureCustomProperties", "WIX_DOWNGRADE_DETECTED;WIX_UPGRADE_DETECTED"],
    ],
    upgrade: [
      ["{710B4979-2448-49B2-80FB-CC89287DA7C6}", null, "5.0.1", null, 1, null, "WIX_UPGRADE_DETECTED"],
      ["{710B4979-2448-49B2-80FB-CC89287DA7C6}", "5.0.1", null, null, 2, null, "WIX_DOWNGRADE_DETECTED"],
    ],
    launchConditions: [
      ["NOT WIX_DOWNGRADE_DETECTED", "A newer version of [ProductName] is already installed."],
    ],
    directories: [
      ["TARGETDIR", "", "SourceDir"], ["LocalAppDataFolder", "TARGETDIR", "."],
      ["V5InstallDir", "LocalAppDataFolder", "C5NATIVE|ComGu5NativeProgram"],
    ],
    features: [["V5Product", "", 1, 8]],
    featureComponents: [["V5Product", "V5DesktopComponent"], ["V5Product", "V5CuaDriverComponent"]],
    components: [
      ["V5DesktopComponent", "{D1A6E376-2498-4977-99B0-D052B137ED9F}", "V5InstallDir", 260, "V5DesktopMarker"],
      ["V5CuaDriverComponent", "{E20518CA-2C00-4378-83D0-1F8FD4ABC27C}", "V5InstallDir", 260, "V5CuaDriverMarker"],
    ],
    files: [
      ["V5DesktopExe", "V5DesktopComponent", "C5HOME.EXE|ComGu5Desktop.exe", 101, 0x4200, 1],
      ["V5CuaDriverExe", "V5CuaDriverComponent", "C5CUA.EXE|comgu-cua-driver.exe", 202, 0x4200, 2],
    ],
    registry: [
      ["V5DesktopMarker", 1, "Software\\ComGu5Native\\Installer", "DesktopBinary", "#1", "V5DesktopComponent"],
      ["V5CuaDriverMarker", 1, "Software\\ComGu5Native\\Installer", "CuaDriverBinary", "#1", "V5CuaDriverComponent"],
    ],
    media: [[1, 1, "#ComGu5Desktop.cab"], [2, 2, "#ComGu5CuaDriver.cab"]],
    removeFiles: [["V5EmptyBinaryDirectory", "V5DesktopComponent", null, "V5InstallDir", 2]],
    members: [
      ["ComGu5Desktop.cab", "V5DesktopExe", 101, "a".repeat(64)],
      ["ComGu5CuaDriver.cab", "V5CuaDriverExe", 202, "b".repeat(64)],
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
  success("exact two payloads");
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
  failure("missing CUA driver payload refused", (a) => { a.payloads.pop(); }, "build payloads");
  failure("missing CUA driver payload row refused", (a) => { a.payloads[1][0] = "ComGu5Core.exe"; }, "build payloads");
  failure("duplicate payload SHA refused", (a) => { a.payloads[1][2] = "a".repeat(64); }, "build payloads");
  failure("system-context installer refused", (_a, b) => { b.properties.push(["ALLUSERS", "1"]); }, "product");
  failure("extra sparse table receipt refused", (_a, b) => { b.tables.length += 1; }, "tables");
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
  failure("missing CUA driver component refused", (_a, b) => { b.components.pop(); }, "components");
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
  failure("missing CUA driver cabinet member refused", (_a, b) => { b.members.pop(); }, "cabinet members");
  failure("different staged SHA refused", (_a, b) => { b.members[0][3] = "c".repeat(64); }, "cabinet members");
  failure("binding field is required", (_a, b) => { delete b.media; }, "shape");
  success("major upgrade replaces older ComGu 5 and blocks downgrades");
  failure("upgrade row with another upgrade code refused", (_a, b) => {
    b.upgrade[0][0] = "{C0E1D22D-A27D-4B43-83E7-C21863C61BD6}";
  }, "major upgrade");
  failure("upgrade range must end at the product version", (_a, b) => {
    b.upgrade[0][2] = "5.0.2";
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
  return passed;
}
