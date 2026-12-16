/**
 * Browser WebAuthn registration ceremony helpers for inline passkey setup in
 * Settings -> Security (zero third-party runtime dependencies).
 */

export type PublicKeyCredentialDescriptorJSON = {
  id: string;
  type: PublicKeyCredentialType;
  transports?: AuthenticatorTransport[];
};

export type PublicKeyCredentialCreationOptionsJSON = {
  rp: { id?: string; name: string };
  user: { id: string; name: string; displayName: string };
  challenge: string;
  pubKeyCredParams: PublicKeyCredentialParameters[];
  timeout?: number;
  excludeCredentials?: PublicKeyCredentialDescriptorJSON[];
  authenticatorSelection?: AuthenticatorSelectionCriteria;
  attestation?: AttestationConveyancePreference;
  extensions?: AuthenticationExtensionsClientInputs;
};

export type RegistrationResponseJSON = {
  id: string;
  rawId: string;
  type: "public-key";
  response: {
    clientDataJSON: string;
    attestationObject: string;
    transports?: AuthenticatorTransport[];
  };
  authenticatorAttachment?: "platform" | "cross-platform";
  clientExtensionResults: AuthenticationExtensionsClientOutputs;
};

export function isPasskeySupported(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof PublicKeyCredential !== "undefined" &&
    typeof navigator !== "undefined" &&
    typeof navigator.credentials?.create === "function"
  );
}

export function isCancelledWebAuthnError(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  const name = (error as { name?: unknown }).name;
  return name === "AbortError" || name === "NotAllowedError";
}

export function base64UrlToUint8Array(value: string): Uint8Array<ArrayBuffer> {
  const padded = value.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (value.length % 4)) % 4);
  const binary = atob(padded);
  const bytes = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

export function bufferToBase64Url(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]!);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function parseCreationOptions(raw: unknown): PublicKeyCredentialCreationOptionsJSON {
  if (!raw || typeof raw !== "object") {
    throw new Error("Invalid passkey registration options.");
  }
  const obj = raw as Record<string, unknown>;
  const rp = obj.rp as Record<string, unknown> | undefined;
  const user = obj.user as Record<string, unknown> | undefined;
  if (
    typeof obj.challenge !== "string" ||
    !obj.challenge ||
    !rp ||
    typeof rp.name !== "string" ||
    !user ||
    typeof user.id !== "string" ||
    typeof user.name !== "string" ||
    typeof user.displayName !== "string" ||
    !Array.isArray(obj.pubKeyCredParams)
  ) {
    throw new Error("Invalid passkey registration options.");
  }
  return obj as PublicKeyCredentialCreationOptionsJSON;
}

export async function createPasskeyCredential(
  rawOptions: unknown,
): Promise<RegistrationResponseJSON> {
  if (!isPasskeySupported()) {
    throw new Error("Passkeys are not supported in this browser.");
  }
  const options = parseCreationOptions(rawOptions);

  const publicKey: PublicKeyCredentialCreationOptions = {
    challenge: base64UrlToUint8Array(options.challenge),
    rp: {
      ...(typeof options.rp.id === "string" && options.rp.id ? { id: options.rp.id } : {}),
      name: options.rp.name,
    },
    user: {
      id: base64UrlToUint8Array(options.user.id),
      name: options.user.name,
      displayName: options.user.displayName,
    },
    pubKeyCredParams: options.pubKeyCredParams,
    ...(typeof options.timeout === "number" ? { timeout: options.timeout } : {}),
    ...(options.authenticatorSelection ? { authenticatorSelection: options.authenticatorSelection } : {}),
    ...(options.attestation ? { attestation: options.attestation } : {}),
    ...(options.extensions ? { extensions: options.extensions } : {}),
    ...(Array.isArray(options.excludeCredentials)
      ? {
          excludeCredentials: options.excludeCredentials.map((item) => ({
            id: base64UrlToUint8Array(item.id),
            type: item.type,
            ...(Array.isArray(item.transports) ? { transports: item.transports } : {}),
          })),
        }
      : {}),
  };

  const credential = await navigator.credentials.create({ publicKey });
  if (!credential || credential.type !== "public-key") {
    throw new Error("Passkey creation returned no credential.");
  }
  const pubKeyCred = credential as PublicKeyCredential;
  const attestation = pubKeyCred.response as AuthenticatorAttestationResponse | undefined;
  if (!attestation?.clientDataJSON || !attestation?.attestationObject) {
    throw new Error("Passkey response is missing attestation data.");
  }

  const rawTransports =
    typeof attestation.getTransports === "function" ? attestation.getTransports() : undefined;
  const transports = Array.isArray(rawTransports)
    ? rawTransports.filter((item): item is AuthenticatorTransport => typeof item === "string" && item.length > 0)
    : [];

  return {
    id: pubKeyCred.id,
    rawId: bufferToBase64Url(pubKeyCred.rawId),
    type: "public-key",
    response: {
      clientDataJSON: bufferToBase64Url(attestation.clientDataJSON),
      attestationObject: bufferToBase64Url(attestation.attestationObject),
      ...(transports.length > 0 ? { transports } : {}),
    },
    ...(pubKeyCred.authenticatorAttachment === "platform" ||
    pubKeyCred.authenticatorAttachment === "cross-platform"
      ? { authenticatorAttachment: pubKeyCred.authenticatorAttachment }
      : {}),
    clientExtensionResults:
      typeof pubKeyCred.getClientExtensionResults === "function"
        ? pubKeyCred.getClientExtensionResults()
        : {},
  };
}
