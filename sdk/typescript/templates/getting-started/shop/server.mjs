import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";

export const PORT = 18770;
const SHOP_DIR = "circular-shop";

export function shopDirectory(home = os.homedir()) {
  return path.join(home, ".local", "share", SHOP_DIR);
}

const host = "127.0.0.1";

function prepareShop(directory, reset) {
  const marker = path.join(directory, `.${SHOP_DIR}`);
  const existing = fs.lstatSync(directory, { throwIfNoEntry: false });
  if (existing) {
    if (!existing.isDirectory() || !fs.lstatSync(marker, { throwIfNoEntry: false })?.isFile()) {
      throw new Error(`Missing shop marker at ${marker}.`);
    }
    if (!reset) return;
  } else {
    fs.mkdirSync(path.dirname(directory), { recursive: true });
  }

  const staging = fs.mkdtempSync(path.join(path.dirname(directory), ".circular-shop-"));
  try {
    for (const name of ["shop.mjs", "LICENSE"]) {
      const copy = path.join(staging, name);
      fs.copyFileSync(new URL(name, import.meta.url), copy);
      if (existing) fs.renameSync(copy, path.join(directory, name));
    }
    if (!existing) {
      fs.writeFileSync(path.join(staging, path.basename(marker)), "");
      try {
        fs.renameSync(staging, directory);
      } catch (error) {
        if (!["EEXIST", "ENOTEMPTY"].includes(error.code)) throw error;
        prepareShop(directory, reset);
      }
    }
  } finally {
    fs.rmSync(staging, { recursive: true, force: true });
  }
}

async function probeShop(timeout = 3500) {
  const url = `http://${host}:${PORT}/api/measure?call=products`;
  let response;
  try {
    response = await fetch(url, { signal: AbortSignal.timeout(timeout) });
  } catch (error) {
    const refused = error?.cause?.code === "ECONNREFUSED";
    const reason = error?.cause?.message ?? error?.message ?? String(error);
    return { state: "unreachable", refused, detail: String(reason).replace(/\s+/g, " ").trim() };
  }
  let result;
  try {
    result = await response.json();
  } catch {
    return {
      state: "unexpected",
      detail: response.ok
        ? `non-JSON response from ${url}`
        : `HTTP ${response.status} from ${url}`,
    };
  }
  if (!response.ok) {
    const message = typeof result?.error === "string" ? `: ${result.error}` : "";
    return { state: "unexpected", detail: `HTTP ${response.status} from ${url}${message}`.replace(/\s+/g, " ").trim() };
  }
  if (result !== null && typeof result === "object" && !Array.isArray(result)
      && result.call === "products" && result.code === 200
      && Number.isInteger(result.count)
      && Number.isInteger(result.took_ms) && result.took_ms >= 0) {
    return { state: "ready" };
  }
  const message = typeof result?.error === "string"
    ? `shop error from ${url}: ${result.error}`
    : `unexpected JSON shape from ${url}`;
  return { state: "unexpected", detail: message.replace(/\s+/g, " ").trim() };
}

function failShop(serverPath, code, detail) {
  const clean = String(detail).replace(/\s+/g, " ").trim();
  const guide = path.resolve(path.dirname(serverPath), "../GUIDE.md");
  console.error(`Getting started (${code}): ${clean}. See the shop reference in ${guide}.`.replace(/\s+/g, " "));
  return { ok: false, code, detail: clean };
}

export async function ensureShopRunning({ directory, serverPath }) {
  const initial = await probeShop();
  if (initial.state === "ready") return { ok: true };
  if (initial.state === "unexpected") {
    return failShop(serverPath, "SHOP_UNEXPECTED_RESPONSE", initial.detail);
  }
  try {
    prepareShop(directory, false);
  } catch (error) {
    return failShop(serverPath, "SHOP_PREPARE_FAILED", error?.message ?? error);
  }
  try {
    const child = spawn(process.execPath, [serverPath], {
      detached: true, stdio: "ignore",
      ...(process.versions.electron && { env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" } }),
    });
    let launchError;
    let childExit;
    child.once("error", error => { launchError = error; });
    child.once("exit", (code, signal) => { childExit = { code, signal }; });
    child.unref();
    const deadline = performance.now() + 5000;
    let lastProbe = initial;
    while (performance.now() < deadline) {
      const slice = Math.ceil(deadline - performance.now());
      if (slice <= 0) break;
      lastProbe = await probeShop(Math.min(3500, slice));
      if (lastProbe.state === "ready") return { ok: true };
      if (lastProbe.state === "unexpected") {
        return failShop(serverPath, "SHOP_UNEXPECTED_RESPONSE", lastProbe.detail);
      }
      if (launchError) {
        return failShop(serverPath, "SHOP_PORT_UNREACHABLE", launchError.message ?? launchError);
      }
      if (childExit) {
        const check = await probeShop(Math.min(500, Math.max(100, Math.ceil(deadline - performance.now()))));
        if (check.state === "ready") return { ok: true };
        if (check.state === "unexpected") {
          return failShop(serverPath, "SHOP_UNEXPECTED_RESPONSE", check.detail);
        }
        const reason = childExit.signal
          ? `shop process exited on ${childExit.signal}`
          : `shop process exited with code ${childExit.code}; port ${PORT} may already be in use`;
        return failShop(serverPath, "SHOP_PORT_UNREACHABLE", reason);
      }
      await delay(Math.max(0, Math.min(50, deadline - performance.now())));
    }
    return failShop(serverPath, "SHOP_PORT_UNREACHABLE", lastProbe.detail || `no response on ${host}:${PORT}`);
  } catch (error) {
    return failShop(serverPath, "SHOP_PORT_UNREACHABLE", error?.message ?? error);
  }
}

function shopLoader(file) {
  let revision;
  let pending;
  let lastError;

  function loadError(error) {
    const reason = String(error?.message ?? error).replace(/\s+/g, " ");
    const message = `Could not load shop.mjs: ${reason}`;
    if (message !== lastError) console.error(message);
    lastError = message;
    return new Error(message);
  }

  return function load() {
    let mtime;
    try {
      mtime = fs.statSync(file, { bigint: true }).mtimeNs;
    } catch (error) {
      revision = undefined;
      throw loadError(error);
    }
    if (mtime !== revision) {
      const reload = pending !== undefined || lastError !== undefined;
      revision = mtime;
      lastError = undefined;
      const url = pathToFileURL(file);
      url.searchParams.set("mtime", mtime.toString());
      pending = import(url.href).then(module => {
        if (typeof module.handle !== "function") throw new Error("Missing handle export.");
        if (reload) console.log("Reloaded shop.mjs.");
        return module.handle;
      }).catch(error => { throw loadError(error); });
    }
    return pending;
  };
}

class BadRequest extends Error {}

async function readBody(request) {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  let body;
  try {
    body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
  } catch {
    throw new BadRequest("Expected a JSON body.");
  }
  if (body === null || typeof body !== "object" || Array.isArray(body)) {
    throw new BadRequest("The JSON body must be an object.");
  }
  return body;
}

async function measureStep(handle, carts, step) {
  const { call, args } = step;
  const start = performance.now();
  let code;
  let body;
  try {
    ({ code, body } = await handle(call, args, carts));
  } catch (error) {
    ({ code, body } = { code: 500, body: { error: String(error?.message ?? error) } });
  }
  const result = { call, code, took_ms: Math.round(performance.now() - start) };
  if (code >= 400) {
    result.error = body?.error;
  } else if (call === "product") {
    const { units, nanos } = body.priceUsd;
    result.id = body.id;
    result.price_usd = (units + nanos / 1e9).toFixed(2);
  } else if (call === "cart") {
    result.count = body.items.length;
  } else if (call === "products" || call === "recommendations") {
    result.count = body.length;
  }
  if (Object.hasOwn(step, "expect")) result.expect = step.expect;
  return result;
}

async function measureScenario(handle, carts, { qa, steps }) {
  if (typeof qa !== "string" || !Array.isArray(steps)) {
    throw new BadRequest("A scenario needs a qa string and a steps array.");
  }
  for (const step of steps) {
    if (typeof step?.call !== "string") throw new BadRequest("Each step needs a call name.");
  }
  const start = performance.now();
  const results = [];
  for (const step of steps) results.push(await measureStep(handle, carts, step));
  return { qa, steps: results, took_ms: Math.round(performance.now() - start) };
}

async function route(request, handle, carts) {
  const { pathname, searchParams } = new URL(request.url, `http://${host}`);
  const method = request.method;
  switch (pathname) {
    case "/api/products":
      if (method === "GET") return handle("products", {}, carts);
      break;
    case "/api/recommendations":
      if (method === "GET") {
        const productIds = searchParams.getAll("productIds").flatMap(ids => ids.split(",")).filter(Boolean);
        return handle("recommendations", { productIds }, carts);
      }
      break;
    case "/api/cart":
      if (method === "GET") return handle("cart", { userId: searchParams.get("sessionId") }, carts);
      if (method === "POST") {
        const { userId, item } = await readBody(request);
        return handle("cart_add", { userId, productId: item?.productId, quantity: item?.quantity }, carts);
      }
      if (method === "DELETE") return handle("cart_empty", await readBody(request), carts);
      break;
    case "/api/checkout":
      if (method === "POST") return handle("checkout", await readBody(request), carts);
      break;
    case "/api/measure":
      if (method === "GET") {
        const call = searchParams.get("call");
        if (call !== "products") throw new BadRequest("Expected call=products.");
        return { code: 200, body: await measureStep(handle, carts, { call }) };
      }
      if (method === "POST") {
        return { code: 200, body: await measureScenario(handle, carts, await readBody(request)) };
      }
      break;
    default: {
      const product = /^\/api\/products\/([^/]+)$/.exec(pathname);
      if (!product) return { code: 404, body: { error: "Unknown shop route." } };
      if (method !== "GET") break;
      let id;
      try {
        id = decodeURIComponent(product[1]);
      } catch {
        throw new BadRequest("Invalid product ID in the URL.");
      }
      return handle("product", { id }, carts);
    }
  }
  return { code: 405, body: { error: "Method not allowed." } };
}

async function main() {
  const directory = shopDirectory();
  const reset = process.argv.slice(2).includes("--reset");
  if (reset) {
    prepareShop(directory, true);
    console.log(`Restored shop.mjs in ${directory}.`);
    if ((await probeShop()).state === "ready") return;
  }
  const load = shopLoader(path.join(directory, "shop.mjs"));
  const carts = new Map();
  const server = http.createServer(async (request, response) => {
    idle.refresh();
    let code;
    let json;
    try {
      const result = await route(request, await load(), carts);
      code = result.code;
      if (code !== 204) json = JSON.stringify(result.body);
    } catch (error) {
      code = error instanceof BadRequest ? 400 : 500;
      json = JSON.stringify({ error: error.message });
    }
    if (json !== undefined) response.setHeader("Content-Type", "application/json");
    response.writeHead(code).end(json);
  });
  const idle = setTimeout(() => server.close(), 2 * 60 * 60 * 1000).unref();
  server.on("error", error => {
    console.error(error.code === "EADDRINUSE" ? `Port ${PORT} is already in use.` : error.message);
    process.exitCode = 1;
  });
  server.listen(PORT, host, () => {
    try {
      prepareShop(directory, false);
      console.log(`Shop at http://${host}:${PORT}\nShop files: ${directory}`);
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
      server.close();
    }
  });
}

const entry = process.argv[1];
if (entry && fs.existsSync(entry) && import.meta.url === pathToFileURL(fs.realpathSync(entry)).href) {
  await main();
}
