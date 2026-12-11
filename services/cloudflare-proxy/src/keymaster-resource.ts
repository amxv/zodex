// Copied unchanged from @amxv/keymaster 0.1.0 (js/keymaster-resource.ts at
// keymaster tag v0.1.0). zodex embeds this file in its binary to deploy the
// Worker, so it carries a copy instead of an npm dependency. Update it by
// copying a newer tag; do not edit by hand.
// keymaster resource-server verifier for Cloudflare Workers and other
// WebCrypto runtimes. It mirrors the Go package github.com/amxv/keymaster/resource:
// unauthenticated requests get a 401 with an RFC 9728 challenge, and only an
// ES256 at+jwt from the configured issuer, for exactly this resource and owner,
// with a lifetime of at most one hour and every required scope, is accepted.
//
// Published as the npm package @amxv/keymaster.

export const METADATA_PATH = "/.well-known/oauth-protected-resource";
const MAX_LIFETIME_SECONDS = 3600;
const CLOCK_SKEW_SECONDS = 60;
const KEY_CACHE_MS = 60 * 60 * 1000;
const KEY_REFRESH_INTERVAL_MS = 60 * 1000;
const MAX_JWKS_BYTES = 64 * 1024;
const MAX_JWKS_KEYS = 16;
const MAX_HEADER_BYTES = 2048;
const MAX_JSON_DEPTH = 16;
const PRIVATE_MEMBERS = ["d", "p", "q", "dp", "dq", "qi", "oth", "k"];

export interface KeymasterConfig {
  /** keymaster origin, for example https://api.keymaster.example.com */
  issuer: string;
  /** this server's canonical MCP URL, for example https://mcp.example.com/mcp */
  resource: string;
  /** the only subject accepted */
  ownerSubject: string;
  /** scopes every request must carry; defaults to ["mcp"] */
  scopes?: string[];
  /** optional fixed JWKS for tests */
  jwks?: { keys: JsonWebKey[] };
  /** optional fetch for tests */
  fetch?: typeof fetch;
}

export interface Principal {
  subject: string;
  clientId: string;
  scopes: string[];
}

type Result = { ok: true; principal: Principal } | { ok: false; status: 401 | 403; error: string };

const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function b64url(value: string): Uint8Array<ArrayBuffer> {
  if (!/^[A-Za-z0-9_-]*$/.test(value)) throw new Error("invalid base64url");
  const padded = value.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (value.length % 4)) % 4);
  const raw = atob(padded);
  return Uint8Array.from(raw, (c) => c.charCodeAt(0));
}

// Parses a JSON object the way the Go verifier does: strict UTF-8, no
// trailing data, at most 16 levels of nesting, and no duplicate member names
// at any depth, which JSON.parse would silently resolve.
function strictObject(bytes: Uint8Array): Record<string, unknown> {
  const text = decoder.decode(bytes);
  const value = JSON.parse(text);
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("object required");
  const stack: (Set<string> | null)[] = [];
  let expectName = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '"') {
      let end = i + 1;
      while (text[end] !== '"') end += text[end] === "\\" ? 2 : 1;
      const members = stack[stack.length - 1];
      if (expectName && members) {
        const name = JSON.parse(text.slice(i, end + 1)) as string;
        if (members.has(name)) throw new Error("duplicate JSON member");
        members.add(name);
        expectName = false;
      }
      i = end;
    } else if (c === "{" || c === "[") {
      stack.push(c === "{" ? new Set() : null);
      if (stack.length > MAX_JSON_DEPTH + 1) throw new Error("JSON nesting limit");
      expectName = c === "{";
    } else if (c === "}" || c === "]") {
      stack.pop();
    } else if (c === ",") {
      expectName = stack[stack.length - 1] instanceof Set;
    }
  }
  return value as Record<string, unknown>;
}

function str(o: Record<string, unknown>, k: string): string | undefined {
  return typeof o[k] === "string" ? (o[k] as string) : undefined;
}
function int(o: Record<string, unknown>, k: string): number | undefined {
  const v = o[k];
  return typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : undefined;
}
function bounded(v: string | undefined): v is string {
  return !!v && v.length <= 512 && !/[\r\n\t ]/.test(v);
}
function validScope(v: string | undefined): v is string {
  return !!v && v.length <= 4096 && /^[ !#-[\]-~]+$/.test(v);
}

// Reads at most max bytes of a response body.
async function readLimited(res: Response, max: number): Promise<Uint8Array> {
  if (Number(res.headers.get("content-length") ?? 0) > max) throw new Error("JWKS response is oversized");
  const reader = res.body?.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  while (reader) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > max) {
      await reader.cancel();
      throw new Error("JWKS response is oversized");
    }
    chunks.push(value);
  }
  const out = new Uint8Array(size);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.byteLength;
  }
  return out;
}

/**
 * Accepts only P-256 public signature keys with unique key IDs, like the Go
 * verifier. Entries of other types are skipped; a malformed or private entry
 * rejects the whole set, so a partly parsed set is never used.
 */
async function parseKeys(bytes: Uint8Array): Promise<Map<string, CryptoKey>> {
  const entries = strictObject(bytes).keys;
  if (!Array.isArray(entries) || entries.length === 0 || entries.length > MAX_JWKS_KEYS) throw new Error("invalid JWKS key count");
  const keys = new Map<string, CryptoKey>();
  const seen = new Set<string>();
  for (const entry of entries) {
    if (typeof entry !== "object" || entry === null || Array.isArray(entry)) throw new Error("JWKS key must be an object");
    const k = entry as Record<string, unknown>;
    const kid = str(k, "kid");
    if (!kid || kid.length > 256) throw new Error("JWKS key must have a bounded kid");
    if (seen.has(kid)) throw new Error("JWKS kid must be unique");
    seen.add(kid);
    if (PRIVATE_MEMBERS.some((name) => name in k)) throw new Error("JWKS must not contain private key material");
    const use = str(k, "use");
    const alg = str(k, "alg");
    if (("use" in k && use !== "sig") || str(k, "kty") !== "EC" || str(k, "crv") !== "P-256") continue;
    if ("alg" in k && alg !== "ES256") continue;
    const x = str(k, "x");
    const y = str(k, "y");
    if (!x || !y || b64url(x).length !== 32 || b64url(y).length !== 32) throw new Error("invalid EC public key");
    keys.set(kid, await crypto.subtle.importKey("jwk", { kty: "EC", crv: "P-256", x, y }, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]));
  }
  if (keys.size === 0) throw new Error("no ES256 signing keys");
  return keys;
}

function httpsOrigin(raw: string, needsPath: boolean): boolean {
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    return false;
  }
  if (u.protocol !== "https:" || u.username || u.password || u.port || u.search || u.hash || raw !== raw.trim()) return false;
  if (u.hostname !== u.hostname.toLowerCase() || !u.hostname.includes(".")) return false;
  const path = u.pathname;
  if (needsPath) return path.length > 1 && !path.endsWith("/") && raw === u.origin + path;
  return raw === u.origin;
}

export class KeymasterVerifier {
  readonly metadataURL: string;
  private readonly scopes: string[];
  private readonly resourcePath: string;
  private keys = new Map<string, CryptoKey>();
  private keysExpire = 0;
  private lastAttempt = 0;
  private refreshing: Promise<void> | null = null;

  constructor(private readonly config: KeymasterConfig, private readonly now: () => number = Date.now) {
    if (!httpsOrigin(config.issuer, false)) throw new Error("KEYMASTER_ISSUER must be an HTTPS origin without a path");
    if (!httpsOrigin(config.resource, true)) throw new Error("MCP_RESOURCE_URL must be this server's public HTTPS MCP URL");
    if (!bounded(config.ownerSubject)) throw new Error("KEYMASTER_OWNER_SUBJECT must name the keymaster owner");
    this.scopes = config.scopes?.length ? [...config.scopes] : ["mcp"];
    for (const s of this.scopes) if (!/^[!#-[\]-~]+$/.test(s)) throw new Error("invalid required scope");
    const u = new URL(config.resource);
    this.resourcePath = u.pathname;
    this.metadataURL = u.origin + METADATA_PATH + u.pathname;
  }

  /** True for the root and path-specific RFC 9728 metadata paths. */
  isMetadataPath(path: string): boolean {
    return path === METADATA_PATH || path === METADATA_PATH + this.resourcePath;
  }

  challenge(error?: string): string {
    let value = `Bearer resource_metadata="${this.metadataURL}", scope="${this.scopes.join(" ")}"`;
    if (error) value += `, error="${error}"`;
    return value;
  }

  metadataResponse(): Response {
    return Response.json(
      { resource: this.config.resource, authorization_servers: [this.config.issuer], scopes_supported: this.scopes, bearer_methods_supported: ["header"] },
      { headers: { "Cache-Control": "public, max-age=300", "Access-Control-Allow-Origin": "*" } },
    );
  }

  unauthorized(status: 401 | 403, error?: string): Response {
    return Response.json(
      { error: status === 401 ? "Unauthorized" : "Forbidden" },
      { status, headers: { "WWW-Authenticate": this.challenge(error), "Access-Control-Expose-Headers": "WWW-Authenticate", "Cache-Control": "no-store" } },
    );
  }

  /** Verifies the request's bearer token. Tokens in the query string are refused. */
  async authenticate(request: Request): Promise<Result> {
    const url = new URL(request.url);
    if (url.searchParams.has("access_token")) return { ok: false, status: 401, error: "invalid_token" };
    const header = request.headers.get("Authorization");
    if (!header) return { ok: false, status: 401, error: "" };
    const match = /^Bearer +(\S+)$/i.exec(header);
    if (!match) return { ok: false, status: 401, error: "invalid_token" };
    return this.verify(match[1]);
  }

  async verify(token: string): Promise<Result> {
    const invalid: Result = { ok: false, status: 401, error: "invalid_token" };
    try {
      if (token.length > 16384) return invalid;
      const parts = token.split(".");
      if (parts.length !== 3) return invalid;
      const header = strictObject(b64url(parts[0]));
      const claims = strictObject(b64url(parts[1]));
      const signature = b64url(parts[2]);
      const kid = str(header, "kid");
      if (b64url(parts[0]).length > MAX_HEADER_BYTES) return invalid;
      if (str(header, "alg") !== "ES256" || !["at+jwt", "application/at+jwt"].includes(str(header, "typ") ?? "") || !kid || kid.length > 256) return invalid;
      for (const name of ["crit", "b64", "jku", "jwk", "x5u", "x5c", "zip"]) if (name in header) return invalid;
      const scope = str(claims, "scope");
      if (
        str(claims, "iss") !== this.config.issuer ||
        str(claims, "aud") !== this.config.resource ||
        str(claims, "sub") !== this.config.ownerSubject ||
        str(claims, "token_use") !== "access" ||
        !bounded(str(claims, "jti")) ||
        !bounded(str(claims, "client_id")) ||
        !validScope(scope)
      ) return invalid;
      const now = Math.floor(this.now() / 1000);
      const exp = int(claims, "exp");
      const iat = int(claims, "iat");
      if (exp === undefined || iat === undefined || exp <= now || iat > now + CLOCK_SKEW_SECONDS || exp <= iat || exp - iat > MAX_LIFETIME_SECONDS) return invalid;
      if ("nbf" in claims) {
        const nbf = int(claims, "nbf");
        if (nbf === undefined || nbf > now + CLOCK_SKEW_SECONDS) return invalid;
      }
      if (signature.length !== 64) return invalid;
      const key = await this.key(kid);
      if (!key) return invalid;
      const data = new TextEncoder().encode(parts[0] + "." + parts[1]);
      if (!(await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, signature, data))) return invalid;
      const scopes = scope.split(" ").filter(Boolean);
      if (!this.scopes.every((s) => scopes.includes(s))) return { ok: false, status: 403, error: "insufficient_scope" };
      return { ok: true, principal: { subject: str(claims, "sub")!, clientId: str(claims, "client_id")!, scopes } };
    } catch {
      return invalid;
    }
  }

  // An unknown kid triggers at most one fetch a minute, so forged tokens cannot
  // cause a request per attempt. Requests that arrive while a fetch is under
  // way wait for it instead of failing.
  private async key(kid: string): Promise<CryptoKey | undefined> {
    const current = () => (this.now() < this.keysExpire ? this.keys.get(kid) : undefined);
    const cached = current();
    if (cached) return cached;
    if (!this.refreshing) {
      const now = this.now();
      if (this.lastAttempt && now - this.lastAttempt < KEY_REFRESH_INTERVAL_MS) return undefined;
      this.lastAttempt = now;
      this.refreshing = this.refresh().finally(() => (this.refreshing = null));
    }
    await this.refreshing;
    return current();
  }

  private async refresh(): Promise<void> {
    try {
      let body: Uint8Array;
      if (this.config.jwks) {
        body = new TextEncoder().encode(JSON.stringify(this.config.jwks));
      } else {
        const res = await (this.config.fetch ?? fetch)(this.config.issuer + "/oauth/jwks.json", { headers: { Accept: "application/json" }, redirect: "manual", signal: AbortSignal.timeout(5000) });
        if (res.status !== 200) throw new Error(`JWKS unavailable: HTTP ${res.status} ${res.headers.get("server") ?? ""} ${res.headers.get("cf-ray") ? "(cf-ray)" : ""}`.trim());
        body = await readLimited(res, MAX_JWKS_BYTES);
      }
      this.keys = await parseKeys(body);
      this.keysExpire = this.now() + KEY_CACHE_MS;
    } catch (error) {
      // Keys are never kept after an unsuccessful refresh. Log why, without the
      // token or response body, so a failing deployment is diagnosable.
      this.keys = new Map();
      console.warn("keymaster: JWKS refresh failed:", error instanceof Error ? `${error.name}: ${error.message}` : String(error));
    }
  }

  /**
   * Serves the metadata paths and protects everything else. Returns a Response
   * for metadata or a rejection, or the verified principal for the caller to
   * continue with.
   */
  async gate(request: Request): Promise<Response | Principal> {
    const url = new URL(request.url);
    if (this.isMetadataPath(url.pathname)) {
      if (request.method === "OPTIONS") return new Response(null, { status: 204, headers: { "Access-Control-Allow-Origin": "*", "Access-Control-Allow-Methods": "GET, HEAD, OPTIONS" } });
      if (request.method !== "GET" && request.method !== "HEAD") return new Response("method not allowed", { status: 405 });
      return this.metadataResponse();
    }
    const result = await this.authenticate(request);
    if (!result.ok) return this.unauthorized(result.status, result.error || undefined);
    return result.principal;
  }
}

/** Builds a verifier from KEYMASTER_ISSUER, MCP_RESOURCE_URL and KEYMASTER_OWNER_SUBJECT. */
export function keymasterFromEnv(env: Record<string, unknown>, scopes?: string[]): KeymasterVerifier {
  return new KeymasterVerifier({ issuer: String(env.KEYMASTER_ISSUER ?? ""), resource: String(env.MCP_RESOURCE_URL ?? ""), ownerSubject: String(env.KEYMASTER_OWNER_SUBJECT ?? ""), scopes });
}
