const fs = require("fs");
const path = require("path");

function patchGenerationHelpers() {
  const targetFile = path.resolve(__dirname, "../node_modules/telegram/tl/generationHelpers.js");

  if (!fs.existsSync(targetFile)) {
    console.log("[patch-telegram] File not found, skipping:", targetFile);
    return;
  }

  let content = fs.readFileSync(targetFile, "utf8");

  if (content.includes("data = Buffer.from(data.buffer, data.byteOffset, data.byteLength);")) {
    console.log("ℹ️ [patch-telegram] telegram/tl/generationHelpers.js is already patched");
    return;
  }

  const originalSnippetLF = `function serializeBytes(data) {
    if (!(data instanceof Buffer)) {
        if (typeof data == "string") {
            data = Buffer.from(data);
        }
        else {
            throw Error(\`Bytes or str expected, not \${data.constructor.name}\`);
        }
    }`;

  const originalSnippetCRLF = originalSnippetLF.replace(/\n/g, "\r\n");

  const patchedSnippet = `function serializeBytes(data) {
    if (!(data instanceof Buffer) && !Buffer.isBuffer(data) && !(data instanceof Uint8Array)) {
        if (typeof data == "string") {
            data = Buffer.from(data);
        }
        else {
            throw Error(\`Bytes or str expected, not \${data.constructor.name}\`);
        }
    } else if (!(data instanceof Buffer)) {
        data = Buffer.from(data.buffer, data.byteOffset, data.byteLength);
    }`;

  if (content.includes(originalSnippetLF)) {
    content = content.replace(originalSnippetLF, patchedSnippet);
    fs.writeFileSync(targetFile, content, "utf8");
    console.log("✅ [patch-telegram] Successfully patched telegram/tl/generationHelpers.js serializeBytes (LF)");
  } else if (content.includes(originalSnippetCRLF)) {
    content = content.replace(originalSnippetCRLF, patchedSnippet.replace(/\n/g, "\r\n"));
    fs.writeFileSync(targetFile, content, "utf8");
    console.log("✅ [patch-telegram] Successfully patched telegram/tl/generationHelpers.js serializeBytes (CRLF)");
  } else {
    // Regex fallback matching regardless of whitespace or line endings
    const regex = /function\s+serializeBytes\s*\(\s*data\s*\)\s*\{[\r\n\s]+if\s*\(\s*!\s*\(\s*data\s+instanceof\s+Buffer\s*\)\s*\)\s*\{[\r\n\s]+if\s*\(\s*typeof\s+data\s*==\s*"string"\s*\)\s*\{[\r\n\s]+data\s*=\s*Buffer\.from\(data\);[\r\n\s]+\}[\r\n\s]+else\s*\{[\r\n\s]+throw\s+Error\(`Bytes or str expected, not \$\{data\.constructor\.name\}`\);[\r\n\s]+\}[\r\n\s]+\}/;
    if (regex.test(content)) {
      content = content.replace(regex, patchedSnippet);
      fs.writeFileSync(targetFile, content, "utf8");
      console.log("✅ [patch-telegram] Successfully patched telegram/tl/generationHelpers.js serializeBytes (regex)");
    } else {
      console.warn("⚠️ [patch-telegram] Could not find target snippet to patch in generationHelpers.js");
    }
  }
}

function patchCommonTypeNotFoundAlert() {
  const targetFile = path.resolve(__dirname, "../node_modules/telegram/errors/Common.js");
  if (!fs.existsSync(targetFile)) {
    console.log("[patch-telegram] File not found, skipping:", targetFile);
    return;
  }

  let content = fs.readFileSync(targetFile, "utf8");
  const marker = "[telegram] Missing MTProto Entity for constructor ID";
  if (content.includes(marker)) {
    console.log("ℹ️ [patch-telegram] telegram/errors/Common.js is already patched");
    return;
  }

  const originalLF = `        if (typeof alert !== "undefined") {
            alert(\`Missing MTProto Entity: Please, make sure to add TL definition for ID \${invalidConstructorId}\`);
        }`;
  const replacementLF = `        if (typeof console !== "undefined" && typeof console.warn === "function") {
            console.warn(\`${marker} \${invalidConstructorId} (remaining bytes: \${remaining.length})\`);
        }`;

  const originalCRLF = originalLF.replace(/\n/g, "\r\n");
  if (content.includes(originalLF)) {
    content = content.replace(originalLF, replacementLF);
    fs.writeFileSync(targetFile, content, "utf8");
    console.log("✅ [patch-telegram] Removed blocking alert() from telegram/errors/Common.js (LF)");
  } else if (content.includes(originalCRLF)) {
    content = content.replace(originalCRLF, replacementLF.replace(/\n/g, "\r\n"));
    fs.writeFileSync(targetFile, content, "utf8");
    console.log("✅ [patch-telegram] Removed blocking alert() from telegram/errors/Common.js (CRLF)");
  } else {
    const regex = /if\s*\(\s*typeof\s+alert\s*!==\s*"undefined"\s*\)\s*\{\s*alert\(`Missing MTProto Entity:[^`]*`\);\s*\}/;
    if (regex.test(content)) {
      content = content.replace(regex, replacementLF.trimStart());
      fs.writeFileSync(targetFile, content, "utf8");
      console.log("✅ [patch-telegram] Removed blocking alert() from telegram/errors/Common.js (regex)");
    } else {
      console.warn("⚠️ [patch-telegram] Could not find alert() snippet to patch in errors/Common.js");
    }
  }
}

function patchMTProtoSenderOrphanRpc() {
  const targetFile = path.resolve(__dirname, "../node_modules/telegram/network/MTProtoSender.js");
  if (!fs.existsSync(targetFile)) {
    console.log("[patch-telegram] File not found, skipping:", targetFile);
    return;
  }

  let content = fs.readFileSync(targetFile, "utf8");
  if (!content.includes("throw new errors_1.TypeNotFoundError(0, Buffer.alloc(0));")) {
    console.log("ℹ️ [patch-telegram] telegram/network/MTProtoSender.js is already patched");
    return;
  }

  const originalLF = `                if (!(reader.tgReadObject() instanceof tl_1.Api.upload.File)) {
                    throw new errors_1.TypeNotFoundError(0, Buffer.alloc(0));
                }`;
  const replacementLF = `                if (!(reader.tgReadObject() instanceof tl_1.Api.upload.File)) {
                    this._log.info(\`Received response without parent request: \${result.body}\`);
                    return;
                }`;

  const originalCRLF = originalLF.replace(/\n/g, "\r\n");
  if (content.includes(originalLF)) {
    content = content.replace(originalLF, replacementLF);
    fs.writeFileSync(targetFile, content, "utf8");
    console.log("✅ [patch-telegram] Patched orphan RPC handling in telegram/network/MTProtoSender.js (LF)");
  } else if (content.includes(originalCRLF)) {
    content = content.replace(originalCRLF, replacementLF.replace(/\n/g, "\r\n"));
    fs.writeFileSync(targetFile, content, "utf8");
    console.log("✅ [patch-telegram] Patched orphan RPC handling in telegram/network/MTProtoSender.js (CRLF)");
  } else {
    const regex = /if\s*\(\s*!\s*\(\s*reader\.tgReadObject\(\)\s+instanceof\s+tl_1\.Api\.upload\.File\s*\)\s*\)\s*\{\s*throw\s+new\s+errors_1\.TypeNotFoundError\(0,\s*Buffer\.alloc\(0\)\);\s*\}/;
    if (regex.test(content)) {
      content = content.replace(regex, replacementLF.trimStart());
      fs.writeFileSync(targetFile, content, "utf8");
      console.log("✅ [patch-telegram] Patched orphan RPC handling in telegram/network/MTProtoSender.js (regex)");
    } else {
      console.warn("⚠️ [patch-telegram] Could not find orphan RPC TypeNotFoundError(0) snippet in MTProtoSender.js");
    }
  }
}

patchGenerationHelpers();
patchCommonTypeNotFoundAlert();
patchMTProtoSenderOrphanRpc();

