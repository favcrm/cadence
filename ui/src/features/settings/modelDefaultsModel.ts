import type {
  AgentHarness,
  AgentProvider,
  AgentProviderKind,
  AgentScope,
  AgentSettingsConfig,
  AgentSettingsObservations,
} from "../../lib/types";

export const ROLES: Array<[string, string]> = [
  ["pm", "PM"],
  ["research", "Research"],
  ["architect", "Architect"],
  ["dev", "Developer"],
  ["qa", "QA"],
  ["devops", "DevOps"],
  ["worker", "Worker"],
];

export const SCOPES: Array<[AgentScope, string]> = [
  ["off", "Not allowed"],
  ["allow", "Allow — all roles"],
  ["master", "Master only"],
  ["worker", "Worker roles only"],
];

export const KINDS: AgentProviderKind[] = ["Pi extension", "native CLI"];

export const UI_LOAD = "Could not load agent settings.";
export const UI_SAVE = "Save failed. The draft is unchanged.";
export const UI_CONFLICT = "The server revision changed. This draft is still here. Reload discards it.";

export function emptyConfig(): AgentSettingsConfig {
  return { harnesses: [], providers: [], models: [], profiles: [], scope: {}, roleDefaults: {}, pins: [] };
}

export function normalize(config: AgentSettingsConfig | null | undefined): AgentSettingsConfig {
  const base = config ?? emptyConfig();
  return {
    harnesses: base.harnesses ?? [],
    providers: base.providers ?? [],
    models: base.models ?? [],
    profiles: base.profiles ?? [],
    scope: base.scope ?? {},
    roleDefaults: base.roleDefaults ?? {},
    pins: base.pins ?? [],
  };
}

export function emptyObs(): AgentSettingsObservations {
  return { harnesses: {}, models: {}, profiles: {} };
}

export function slug(value: string): string {
  return value.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

export function fact(value: boolean | null | undefined): string {
  if (value === true) return "yes";
  if (value === false) return "no";
  return "unknown";
}

export function ago(iso: string): string {
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return iso;
  const seconds = Math.max(0, Math.round((Date.now() - then) / 1000));
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours}h ago`;
  return `${Math.round(hours / 24)}d ago`;
}

export function providerOf(config: AgentSettingsConfig, modelId: string): AgentProvider | undefined {
  const model = config.models.find((item) => item.id === modelId);
  return model ? config.providers.find((item) => item.id === model.provider) : undefined;
}

export function allowed(config: AgentSettingsConfig, modelId: string): boolean {
  const provider = providerOf(config, modelId);
  if (!provider?.gate) return true;
  const scope = config.scope[modelId] ?? "off";
  return scope === "allow" || scope === "worker";
}

/** Mockup "serves" column: which providers a harness can launch on, derived from the draft. */
export function servesOf(config: AgentSettingsConfig, harness: AgentHarness): string {
  if (harness.id === "pi") {
    const extensions = config.providers.filter((item) => item.kind === "Pi extension").length;
    return extensions ? `${extensions} providers` : "—";
  }
  const own = config.providers.find((item) => item.id === harness.id && item.kind === "native CLI");
  return own ? own.label : "—";
}

export function problemsOf(config: AgentSettingsConfig): string[] {
  const found: string[] = [];
  const seen = (label: string, ids: string[]) => {
    const bag = new Set<string>();
    for (const id of ids) {
      if (!id.trim()) found.push(`${label} is missing an id`);
      else if (bag.has(id)) found.push(`Duplicate ${label.toLowerCase()} id “${id}”`);
      else bag.add(id);
    }
  };
  seen("Harness", config.harnesses.map((item) => item.id));
  seen("Provider", config.providers.map((item) => item.id));
  seen("Model", config.models.map((item) => item.id));
  seen("Profile", config.profiles.map((item) => item.id));
  for (const harness of config.harnesses) {
    if (!harness.label.trim()) found.push(`Harness “${harness.id || "new"}” needs a label`);
    if (!harness.cli.trim()) found.push(`Harness “${harness.id || "new"}” needs a registered adapter name`);
  }
  for (const provider of config.providers) {
    if (!provider.label.trim()) found.push(`Provider “${provider.id || "new"}” needs a label`);
    if (!KINDS.includes(provider.kind)) found.push(`${provider.label || provider.id}: kind must be a supported provider kind`);
    if (provider.kind === "native CLI" && provider.gate) found.push(`${provider.label}: native CLI models are not on the Pi allow list`);
  }
  for (const model of config.models) {
    if (!config.providers.some((item) => item.id === model.provider)) found.push(`Model “${model.id}” has no provider`);
  }
  for (const profile of config.profiles) {
    if (!ROLES.some(([id]) => id === profile.role)) found.push(`${profile.id}: role “${profile.role}” is not a team role`);
    if (profile.model !== "inherit" && !config.models.some((item) => item.id === profile.model)) {
      found.push(`${profile.id}: model “${profile.model}” no longer exists`);
    } else if (profile.model !== "inherit" && !allowed(config, profile.model)) {
      found.push(`${profile.id}: “${profile.model}” is not enabled for worker agents`);
    }
  }
  for (const [role, model] of Object.entries(config.roleDefaults)) {
    if (!model) continue;
    if (!config.models.some((item) => item.id === model)) found.push(`Role default ${role}: “${model}” no longer exists`);
  }
  for (const pin of config.pins) {
    if (!pin.pkg.trim() || !pin.pinned.trim()) found.push("A package pin needs both a package and a pinned version");
  }
  return found;
}

export function fileBadge(files: Array<{ status: string }> | undefined): { text: string; cls: string } {
  if (!files || !files.length) return { text: "no file status", cls: "plain" };
  if (files.some((file) => file.status === "unmanaged")) return { text: "unmanaged file", cls: "b-warn" };
  if (files.some((file) => file.status === "needs sync")) {
    const count = files.filter((file) => file.status === "needs sync").length;
    return { text: `${count} file${count > 1 ? "s" : ""} need sync`, cls: "b-warn" };
  }
  if (files.some((file) => file.status === "not written")) return { text: "files not written yet", cls: "plain" };
  if (files.every((file) => file.status === "in sync")) return { text: "files in sync", cls: "b-ok" };
  return { text: "file status unknown", cls: "plain" };
}
