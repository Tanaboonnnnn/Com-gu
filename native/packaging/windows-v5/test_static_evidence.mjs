import { verifyStaticPackageEvidence } from "./verify_static_evidence.mjs";

// No files, subprocess, MSI, external package or account data in these cases.
export function runCases(verify = verifyStaticPackageEvidence) {
  const desktop = ["ComGu5Desktop.exe", 101, "a".repeat(64), "amd64", "pe32+"];
  const core = ["ComGu5Core.exe", 202, "b".repeat(64), "amd64", "pe32+"];
  const code = "{AFE249E0-A551-445A-8EF2-FF5C097B4342}";
  const build = () => ({ productCode: code, version: "5.0.0", payloads: [desktop.slice(), core.slice()] });
  const snapshot = () => ({
    summary: ["x64;1033", 10],
    tables: ["Property", "Directory", "Feature", "FeatureComponents", "Component", "File", "Registry", "Media", "RemoveFile"],
    properties: [
      ["ProductName", "ComGu 5"], ["Manufacturer", "ComGu"], ["ProductCode", code],
      ["ProductVersion", "5.0.0"], ["ProductLanguage", "1033"],
      ["UpgradeCode", "{710B4979-2448-49B2-80FB-CC89287DA7C6}"],
    ],
    directories: [
      ["TARGETDIR", "", "SourceDir"], ["LocalAppDataFolder", "TARGETDIR", "."],
      ["V5InstallDir", "LocalAppDataFolder", "C5NATIVE|ComGu5NativeProgram"],
    ],
    features: [["V5Product", "", 1, 8]],
    featureComponents: [["V5Product", "V5DesktopComponent"], ["V5Product", "V5CoreComponent"]],
    components: [
      ["V5DesktopComponent", "{D1A6E376-2498-4977-99B0-D052B137ED9F}", "V5InstallDir", 260, "V5DesktopMarker"],
      ["V5CoreComponent", "{0AA74958-F548-4683-A7AA-F70ECA6A6F9A}", "V5InstallDir", 260, "V5CoreMarker"],
    ],
    files: [
      ["V5DesktopExe", "V5DesktopComponent", "C5HOME.EXE|ComGu5Desktop.exe", 101, 0x4200, 1],
      ["V5CoreExe", "V5CoreComponent", "C5CORE.EXE|ComGu5Core.exe", 202, 0x4200, 2],
    ],
    registry: [
      ["V5DesktopMarker", 1, "Software\\ComGu5Native\\Installer", "DesktopBinary", "#1", "V5DesktopComponent"],
      ["V5CoreMarker", 1, "Software\\ComGu5Native\\Installer", "CoreBinary", "#1", "V5CoreComponent"],
    ],
    media: [[1, 1, "#ComGu5Desktop.cab"], [2, 2, "#ComGu5Core.cab"]],
    removeFiles: [["V5EmptyBinaryDirectory", "V5DesktopComponent", null, "V5InstallDir", 2]],
    members: [
      ["ComGu5Desktop.cab", "V5DesktopExe", 101, "a".repeat(64)],
      ["ComGu5Core.cab", "V5CoreExe", 202, "b".repeat(64)],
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
  failure("an EXE for the wrong machine cannot pass", (a) => { a.payloads[1][3] = "arm64"; }, "build payloads");
  failure("Home and Core require independent content", (a) => { a.payloads[1][2] = a.payloads[0][2]; }, "build payloads");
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
    b.removeFiles[0][2] = "ComGu5Core.exe";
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
    b.files[1][4] = 0x4000;
  }, "files");
  failure("component not linked to feature refused", (_a, b) => { b.featureComponents.pop(); }, "feature components");
  failure("file keypaths do not stand for HKCU", (_a, b) => { b.components[0][4] = "V5DesktopExe"; }, "components");
  failure("legacy registry namespace refused", (_a, b) => { b.registry[1][2] = "Software\\ComGu"; }, "registry");
  failure("source alias in a long-name row refused", (_a, b) => { b.files[0][2] = "..|ComGu5Desktop.exe"; }, "files");
  failure("unordered media sequence implies different package", (_a, b) => { b.media[1][1] = 3; }, "media");
  failure("cross-cab member refused", (_a, b) => { b.members[1][1] = "V5DesktopExe"; }, "cabinet members");
  failure("additional cabinet member refused", (_a, b) => { b.members.push(b.members[1].slice()); }, "cabinet members");
  failure("different staged SHA refused", (_a, b) => { b.members[0][3] = "c".repeat(64); }, "cabinet members");
  failure("binding field is required", (_a, b) => { delete b.media; }, "shape");
  return passed;
}
