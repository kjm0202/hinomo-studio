import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

const [keyPath, version, archive, unpacked] = process.argv.slice(2);
const keys = JSON.parse(readFileSync(new URL("./update-keys.json", import.meta.url)));
const managed = readFileSync(new URL("./portable-files.txt", import.meta.url), "utf8").trim().split(/\r?\n/);
const digest = bytes => createHash("sha256").update(bytes).digest("hex");

function signPackage() {
  const key = keyPath === "-"
    ? createPrivateKey({ key: Buffer.from(process.env.HINOMO_AMD_SIGNING_KEY, "base64"), format: "der", type: "pkcs8" })
    : createPrivateKey(readFileSync(keyPath));
  const publicKey = createPublicKey(key);
  const raw = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url").toString("hex");
  const key_id = Object.keys(keys).find(id => keys[id] === raw);
  if (key.asymmetricKeyType !== "ed25519" || !key_id || !/^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)-amd\.[1-9]\d*$/.test(version) ||
      basename(archive) !== `HinomoStudio-v${version}-windows-x64-portable.zip`) {
    throw Error();
  }
  const zip = readFileSync(archive);
  const files = ["hinomo-desktop.exe", ...managed].map(path => {
    const bytes = readFileSync(join(unpacked, path));
    return { path, size: bytes.length, sha256: digest(bytes) };
  });
  const bytes = Buffer.from(JSON.stringify({
    manifest_version: 1, product_id: "hinomo-studio-amd", platform: "windows-x64-portable",
    version, tag: "v" + version, key_id, published_at: new Date().toISOString(),
    min_updater_version: "1.3.0-amd.2", zip_filename: basename(archive), zip_size: zip.length,
    zip_sha256: digest(zip), files,
  }, null, 2) + "\n");
  const path = join(dirname(archive), "update-manifest.json");
  writeFileSync(path, bytes);
  writeFileSync(path + ".sig", sign(null, bytes, key));
  if (!verify(null, readFileSync(path), publicKey, readFileSync(path + ".sig"))) throw Error();
  console.log("Verified update signature", key_id, files.length);
}

try {
  signPackage();
} catch {
  console.error("Cannot sign or verify portable package");
  process.exitCode = 1;
}
