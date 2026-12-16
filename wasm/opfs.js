import init, { decodeLooseObject, prepareBlob } from "./pkg/tinygit_wasm.js";

const encoder = new TextEncoder();

function objectPath(hash) {
  if (typeof hash !== "string" || !/^[0-9a-f]{40}$/.test(hash)) {
    throw new TypeError("expected a SHA-1 object ID");
  }
  return `objects/${hash.slice(0, 2)}/${hash.slice(2)}`;
}

async function fileHandle(root, path, create = false) {
  const parts = path.split("/");
  const name = parts.pop();
  try {
    for (const part of parts) root = await root.getDirectoryHandle(part, { create });
    return await root.getFileHandle(name, { create });
  } catch (error) {
    if (!create && error.name === "NotFoundError") return null;
    throw error;
  }
}

async function readFile(root, path) {
  const handle = await fileHandle(root, path);
  if (!handle) return null;
  return new Uint8Array(await (await handle.getFile()).arrayBuffer());
}

function notFound(code, name) {
  return Object.assign(new Error(`${code}: ${name}`), { code });
}

export async function openOpfsRepository(directory) {
  await init();
  const git = await directory.getDirectoryHandle(".git");
  await git.getDirectoryHandle("objects");

  async function load(hash) {
    const path = objectPath(hash);
    const bytes = await readFile(git, path);
    if (!bytes) throw notFound("ObjectNotFound", hash);
    try {
      return decodeLooseObject(bytes, hash);
    } catch (cause) {
      throw new Error(`${path}: ${cause.message}`, { cause });
    }
  }

  return {
    async rawObject(hash) {
      const object = await load(hash);
      try {
        return { type: object.type, bytes: object.bytes };
      } finally {
        object.free();
      }
    },

    async readObject(hash) {
      const object = await load(hash);
      try {
        return { type: object.type, size: object.size, hash };
      } finally {
        object.free();
      }
    },

    async writeBlob(data) {
      const blob = prepareBlob(typeof data === "string" ? encoder.encode(data) : data);
      try {
        const hash = blob.hash;
        await navigator.locks.request("tinygit:opfs", async () => {
          const path = objectPath(hash);
          if (await fileHandle(git, path)) {
            (await load(hash)).free();
            return;
          }
          const file = await fileHandle(git, path, true);
          const writer = await file.createWritable();
          try {
            await writer.write(blob.compressed);
            await writer.close();
          } catch (error) {
            await writer.abort().catch(() => {});
            throw error;
          }
        });
        return hash;
      } finally {
        blob.free();
      }
    },
  };
}
