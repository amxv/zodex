import { beforeAll, describe, expect, test } from "bun:test";
import { handleRequest, resolveRoute } from "./index.js";
import { KeymasterVerifier } from "./keymaster-resource";

const issuer = "https://api.keymaster.example.com";
const resource = "https://worker.example/mcp";
const env = {
  SPRITE_ORIGIN: "https://example.sprites.app",
  ZODEX_WORKER_BUILD: "0.1.0-testbuild",
  KEYMASTER_ISSUER: issuer,
  KEYMASTER_OWNER_SUBJECT: "owner",
  SPRITE_MCP_KEY: "sprite-capability-key",
};

function noSleep() {
  return Promise.resolve();
}

const b64 = (bytes) => Buffer.from(bytes).toString("base64url");
let signingKey;
let keymaster;
let token;

async function accessToken(overrides = {}) {
  const now = Math.floor(Date.now() / 1000);
  const claims = {
    iss: issuer, aud: resource, sub: "owner", iat: now, exp: now + 3600, jti: "jti", scope: "mcp",
    client_id: "https://chatgpt.com/oauth/client.json", token_use: "access", ...overrides,
  };
  const input = `${b64(JSON.stringify({ alg: "ES256", typ: "at+jwt", kid: "k1" }))}.${b64(JSON.stringify(claims))}`;
  const signature = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, signingKey, new TextEncoder().encode(input));
  return `${input}.${b64(new Uint8Array(signature))}`;
}

beforeAll(async () => {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const { x, y } = await crypto.subtle.exportKey("jwk", pair.publicKey);
  signingKey = pair.privateKey;
  keymaster = new KeymasterVerifier({
    issuer, resource, ownerSubject: "owner",
    jwks: { keys: [{ kty: "EC", crv: "P-256", x, y, kid: "k1", use: "sig", alg: "ES256" }] },
  });
  token = await accessToken();
});

function mcpRequest(path = "/mcp", init = {}) {
  return new Request(`https://worker.example${path}`, {
    method: "POST",
    body: "{}",
    ...init,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json", ...init.headers },
  });
}

describe("routing", () => {
  test("exposes status and removes docs proxy behavior", async () => {
    expect(resolveRoute("/").kind).toBe("status");
    expect(resolveRoute("/status").kind).toBe("status");
    expect(resolveRoute("/docs").kind).toBe("not-found");

    const response = await handleRequest(
      new Request("https://worker.example/docs"),
      env,
      { fetch: () => Promise.reject(new Error("must not fetch")), sleep: noSleep },
    );
    expect(response.status).toBe(404);
  });

  test("status reports non-secret component and build identity", async () => {
    const response = await handleRequest(new Request("https://worker.example/status"), env);
    expect(response.status).toBe(200);
    expect(response.headers.get("x-zodex-worker-build")).toBe(env.ZODEX_WORKER_BUILD);
    expect(await response.json()).toEqual({
      ok: true,
      component: "zodex-cloudflare-worker",
      build: env.ZODEX_WORKER_BUILD,
      spriteOrigin: env.SPRITE_ORIGIN,
      authorizationServer: issuer,
      routes: [
        "/", "/status", "/health", "/mcp", "/mcp/",
        "/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp",
      ],
    });
  });
});

describe("keymaster authorization", () => {
  const mustNotFetch = { fetch: () => Promise.reject(new Error("must not fetch")), sleep: noSleep };

  test("serves protected resource metadata for this Worker's MCP URL", async () => {
    for (const path of ["/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp"]) {
      const response = await handleRequest(new Request(`https://worker.example${path}`), env, mustNotFetch);
      expect(response.status).toBe(200);
      expect(await response.json()).toMatchObject({ resource, authorization_servers: [issuer] });
    }
  });

  test("challenges MCP requests without a valid token and never reaches the Sprite", async () => {
    const missing = await handleRequest(
      new Request("https://worker.example/mcp?key=sprite-capability-key", { method: "POST", body: "{}" }),
      env,
      { ...mustNotFetch, keymaster },
    );
    expect(missing.status).toBe(401);
    expect(missing.headers.get("www-authenticate")).toBe(
      'Bearer resource_metadata="https://worker.example/.well-known/oauth-protected-resource/mcp", scope="mcp"',
    );
    for (const claims of [{ aud: "https://other.example/mcp" }, { sub: "someone" }, { iss: "https://evil.example" }]) {
      const denied = await handleRequest(
        mcpRequest("/mcp", { headers: { authorization: `Bearer ${await accessToken(claims)}` } }),
        env,
        { ...mustNotFetch, keymaster },
      );
      expect(denied.status).toBe(401);
    }
  });

  test("fails closed when keymaster or the Sprite key is not configured", async () => {
    const noIssuer = await handleRequest(mcpRequest(), { ...env, KEYMASTER_ISSUER: "" }, mustNotFetch);
    expect(noIssuer.status).toBe(503);
    const noKey = await handleRequest(mcpRequest(), { ...env, SPRITE_MCP_KEY: "" }, { ...mustNotFetch, keymaster });
    expect(noKey.status).toBe(503);
  });

  test("forwards a verified request with the Sprite key and without the client's token or query", async () => {
    const calls = [];
    const fetchImpl = async (url, init) => {
      calls.push({ url: String(url), authorization: new Headers(init?.headers).get("authorization") });
      return new Response(String(url).endsWith("/health") ? "ready" : "{}", { status: 200 });
    };
    const response = await handleRequest(mcpRequest("/mcp?key=client-guess&trace=1"), env, { fetch: fetchImpl, sleep: noSleep, keymaster });
    expect(response.status).toBe(200);
    const mcpCall = calls.find((call) => call.url.includes("/mcp/"));
    expect(mcpCall.url).toBe(`${env.SPRITE_ORIGIN}/mcp/?key=sprite-capability-key`);
    expect(mcpCall.authorization).toBeNull();
  });
});

describe("wake and forwarding", () => {
  test("health retries idempotent transient failures", async () => {
    const statuses = [503, 502, 200];
    const calls = [];
    const fetchImpl = async (url) => {
      calls.push(String(url));
      return new Response("ok", { status: statuses.shift() });
    };

    const response = await handleRequest(
      new Request("https://worker.example/health"),
      env,
      { fetch: fetchImpl, sleep: noSleep },
    );

    expect(response.status).toBe(200);
    expect(calls).toHaveLength(3);
    expect(calls.every((url) => url === `${env.SPRITE_ORIGIN}/health`)).toBe(true);
  });

  test("health returns the final retryable response without canceling its body", async () => {
    const fetchImpl = async () => new Response("still starting", { status: 503 });
    const response = await handleRequest(
      new Request("https://worker.example/health"),
      env,
      { fetch: fetchImpl, sleep: noSleep },
    );

    expect(response.status).toBe(503);
    expect(await response.text()).toBe("still starting");
  });

  test("dispatches an MCP request once even for a retryable upstream status", async () => {
    const calls = [];
    const fetchImpl = async (url, init) => {
      calls.push({ url: String(url), method: init?.method });
      if (String(url).endsWith("/health")) {
        return new Response("ready", { status: 200 });
      }
      return new Response("busy", { status: 503 });
    };

    const response = await handleRequest(
      mcpRequest("/mcp", { body: JSON.stringify({ jsonrpc: "2.0", method: "tools/call" }) }),
      env,
      { fetch: fetchImpl, sleep: noSleep, keymaster },
    );

    expect(response.status).toBe(503);
    const mcpCalls = calls.filter((call) => call.url.includes("/mcp/"));
    expect(mcpCalls).toHaveLength(1);
    expect(mcpCalls[0].url).toBe(`${env.SPRITE_ORIGIN}/mcp/?key=sprite-capability-key`);
  });

  test("does not replay MCP after an ambiguous network failure", async () => {
    let mcpCalls = 0;
    const fetchImpl = async (url) => {
      if (String(url).endsWith("/health")) {
        return new Response("ready", { status: 200 });
      }
      mcpCalls += 1;
      throw new Error("late upstream reset");
    };

    const response = await handleRequest(mcpRequest(), env, { fetch: fetchImpl, sleep: noSleep, keymaster });

    expect(response.status).toBe(502);
    expect(mcpCalls).toBe(1);
    expect((await response.json()).detail).toContain("late upstream reset");
  });

  test("preserves streamed upstream responses", async () => {
    const encoder = new TextEncoder();
    const stream = new ReadableStream({
      start(controller) {
        controller.enqueue(encoder.encode("one"));
        controller.enqueue(encoder.encode("two"));
        controller.close();
      },
    });
    const fetchImpl = async (url) => {
      if (String(url).endsWith("/health")) {
        return new Response("ready", { status: 200 });
      }
      return new Response(stream, { status: 200, headers: { "x-upstream": "yes" } });
    };

    const response = await handleRequest(mcpRequest(), env, { fetch: fetchImpl, sleep: noSleep, keymaster });

    expect(response.headers.get("x-upstream")).toBe("yes");
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(await response.text()).toBe("onetwo");
  });
});
