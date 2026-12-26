// Fixed stock build-only consumer of the in-process typed reader's detached JSON envelope.
// Never reads the MSI, accesses a local profile, executes an app, or sends network traffic.
import { verifyStaticPackageEvidence } from "./verify_static_evidence.mjs";

const LIMIT = 16384;

async function main() {
  const parts = [];
  let size = 0;
  for await (const part of process.stdin) {
    size += part.length;
    if (size > LIMIT) throw new TypeError("collector envelope limit");
    parts.push(part);
  }
  const raw = new TextDecoder("utf-8", { fatal: true }).decode(Buffer.concat(parts, size));
  const value = JSON.parse(raw);
  function exact(object, keys) {
    return object && Object.getPrototypeOf(object) === Object.prototype
      && Object.keys(object).length === keys.length && keys.every(k => Object.hasOwn(object, k));
  }
  if (!exact(value, ["build", "observed", "msi"])
    || !exact(value.msi, ["bytes", "sha256"])
    || !Number.isSafeInteger(value.msi.bytes) || value.msi.bytes <= 0
    || value.msi.bytes > 65 * 1024 * 1024
    || typeof value.msi.sha256 !== "string" || value.msi.sha256.length !== 64
    || !/^[0-9a-f]{64}$/.test(value.msi.sha256)) {
    throw new TypeError("collector envelope shape");
  }
  verifyStaticPackageEvidence(value.build, value.observed);
  process.stdout.write("PRODUCT_MSI_STATIC_PASS"
    + " msi_bytes=" + value.msi.bytes + " msi_sha256=" + value.msi.sha256
    + " role_count=6 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN\n");
}

try {
  await main();
} catch {
  process.stderr.write("PRODUCT_MSI_STATIC_REFUSED\n");
  process.exitCode = 1;
}
