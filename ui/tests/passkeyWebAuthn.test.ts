/**
 * WebAuthn registration ceremony helpers unit tests.
 */
declare function require(name: string): any;
export {};

function ok(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

function equal(actual: unknown, expected: unknown, why: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${why}: expected ${e}, got ${a}`);
}

function makeFakeWindow() {
  const createdOpts: unknown[] = [];
  let nextResult: unknown = {
    id: "cred-id-1",
    rawId: new Uint8Array([1, 2, 3, 255]).buffer,
    type: "public-key",
    authenticatorAttachment: "platform",
    response: {
      clientDataJSON: new Uint8Array([10, 20, 30]).buffer,
      attestationObject: new Uint8Array([40, 50, 60]).buffer,
      getTransports: () => ["internal", "hybrid"],
    },
    getClientExtensionResults: () => ({ credProps: { rk: true } }),
  };

  return {
    createdOpts,
    setResult(val: unknown) {
      nextResult = val;
    },
    windowObj: {},
    publicKeyCredentialObj: function PublicKeyCredential() {},
    navigatorObj: {
      credentials: {
        create: async (arg: { publicKey: unknown }) => {
          createdOpts.push(arg.publicKey);
          return nextResult;
        },
      },
    },
  };
}

async function main() {
  const mod = require("../src/features/settings/passkeyWebAuthn") as typeof import("../src/features/settings/passkeyWebAuthn");

  const prevWindow = (globalThis as Record<string, unknown>).window;
  const prevPkc = (globalThis as Record<string, unknown>).PublicKeyCredential;
  const prevNav = (globalThis as Record<string, unknown>).navigator;

  try {
    delete (globalThis as Record<string, unknown>).window;
    delete (globalThis as Record<string, unknown>).PublicKeyCredential;
    ok(mod.isPasskeySupported() === false, "unsupported when window/PublicKeyCredential missing");

    equal(
      mod.isCancelledWebAuthnError(Object.assign(new Error("aborted"), { name: "NotAllowedError" })),
      true,
      "NotAllowedError treated as cancelled",
    );
    equal(
      mod.isCancelledWebAuthnError(Object.assign(new Error("aborted"), { name: "AbortError" })),
      true,
      "AbortError treated as cancelled",
    );
    equal(mod.isCancelledWebAuthnError(new Error("network")), false, "generic error not cancelled");

    const sample = new Uint8Array([0, 1, 254, 255, 65, 66]);
    const encoded = mod.bufferToBase64Url(sample.buffer);
    const decoded = mod.base64UrlToUint8Array(encoded);
    equal(Array.from(decoded), Array.from(sample), "base64url round-trip preserves bytes");

    const fake = makeFakeWindow();
    Object.defineProperty(globalThis, "window", { value: fake.windowObj, configurable: true, writable: true });
    Object.defineProperty(globalThis, "PublicKeyCredential", {
      value: fake.publicKeyCredentialObj,
      configurable: true,
      writable: true,
    });
    Object.defineProperty(globalThis, "navigator", { value: fake.navigatorObj, configurable: true, writable: true });

    ok(mod.isPasskeySupported() === true, "supported when globals exist");

    const challengeBytes = new Uint8Array([9, 8, 7, 6]);
    const userIdBytes = new Uint8Array([11, 22, 33]);
    const excludeBytes = new Uint8Array([44, 55]);

    const res = await mod.createPasskeyCredential({
      rp: { id: "cadencecloud.app", name: "Cadence" },
      user: {
        id: mod.bufferToBase64Url(userIdBytes.buffer),
        name: "user@example.com",
        displayName: "Test User",
      },
      challenge: mod.bufferToBase64Url(challengeBytes.buffer),
      pubKeyCredParams: [{ type: "public-key", alg: -7 }],
      timeout: 60000,
      excludeCredentials: [
        {
          id: mod.bufferToBase64Url(excludeBytes.buffer),
          type: "public-key",
          transports: ["internal"],
        },
      ],
    });

    const sent = fake.createdOpts[0] as {
      rp: { id: string; name: string };
      challenge: Uint8Array;
      user: { id: Uint8Array; name: string };
      excludeCredentials: Array<{ id: Uint8Array; transports?: string[] }>;
    };
    equal(sent.rp, { id: "cadencecloud.app", name: "Cadence" }, "forwards rp.id and rp.name");
    equal(Array.from(sent.challenge), [9, 8, 7, 6], "decodes challenge bytes");
    equal(Array.from(sent.user.id), [11, 22, 33], "decodes user.id bytes");
    equal(Array.from(sent.excludeCredentials[0]!.id), [44, 55], "decodes excludeCredentials id bytes");

    equal(res.id, "cred-id-1", "keeps credential id");
    equal(res.type, "public-key", "keeps credential type");
    equal(res.authenticatorAttachment, "platform", "captures authenticatorAttachment");
    equal(Array.from(mod.base64UrlToUint8Array(res.rawId)), [1, 2, 3, 255], "encodes rawId");
    equal(
      Array.from(mod.base64UrlToUint8Array(res.response.clientDataJSON)),
      [10, 20, 30],
      "encodes clientDataJSON",
    );
    equal(
      Array.from(mod.base64UrlToUint8Array(res.response.attestationObject)),
      [40, 50, 60],
      "encodes attestationObject",
    );
    equal(res.response.transports, ["internal", "hybrid"], "captures response transports");
    equal(res.clientExtensionResults, { credProps: { rk: true } }, "captures client extension results");

    fake.setResult(null);
    let threwNull = false;
    try {
      await mod.createPasskeyCredential({
        rp: { name: "Cadence" },
        user: { id: mod.bufferToBase64Url(userIdBytes.buffer), name: "u", displayName: "U" },
        challenge: mod.bufferToBase64Url(challengeBytes.buffer),
        pubKeyCredParams: [{ type: "public-key", alg: -7 }],
      });
    } catch {
      threwNull = true;
    }
    ok(threwNull, "throws when navigator.credentials.create resolves null");
  } finally {
    if (prevWindow !== undefined) Object.defineProperty(globalThis, "window", { value: prevWindow, configurable: true, writable: true });
    if (prevPkc !== undefined) Object.defineProperty(globalThis, "PublicKeyCredential", { value: prevPkc, configurable: true, writable: true });
    if (prevNav !== undefined) Object.defineProperty(globalThis, "navigator", { value: prevNav, configurable: true, writable: true });
  }

  console.log("passkeyWebAuthn tests passed");
}

main().catch((err) => {
  console.error(err);
  require("process").exit(1);
});
