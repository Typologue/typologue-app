import {
  engine,
  type ProviderAuthStart,
  type ReasoningControl,
  type RemoteAuthMode,
  type RemoteProtocol,
  type RemoteProviderProfile,
  type RemoteProviderProfileInput,
  type TaskModelRoutingConfig,
  type TaskRouteKey,
  type TaskRouteSource,
} from "./bridge";

export type RemoteLlmScreen = "api-profiles" | "api-profile-editor" | "model-routing";

export interface RemoteLlmHost {
  t: (key: string, params?: Record<string, string | number>) => string;
  escape: (value: string) => string;
  icon: (name: string) => string;
  backButton: (action: string, labelKey?: string, focusKey?: string) => string;
  onNavigate: (screen: RemoteLlmScreen, profileId?: string) => void;
  onBack: () => void;
  onChanged: (profiles: RemoteProviderProfile[], routing: TaskModelRoutingConfig) => void;
  report: (failure: unknown) => void;
}

interface ProtocolPreset {
  baseUrl: string;
  defaultModel: string;
}

const PROTOCOL_PRESETS: Record<RemoteProtocol, ProtocolPreset> = {
  openai_compatible: {
    baseUrl: "https://api.openai.com/v1",
    defaultModel: "gpt-5.4-mini",
  },
  anthropic: {
    baseUrl: "https://api.anthropic.com/v1",
    defaultModel: "claude-sonnet-4-6",
  },
  gemini: {
    baseUrl: "https://generativelanguage.googleapis.com/v1beta",
    defaultModel: "gemini-2.5-flash",
  },
};

const REASONING_LEVELS: ReasoningControl[] = ["off", "minimal", "low", "medium", "high"];

export const TASK_ROUTE_META: ReadonlyArray<{
  key: TaskRouteKey;
  labelKey: string;
  localMode: string;
  localLabelKey: string;
}> = [
  {
    key: "sentenceTranslation",
    labelKey: "llm.routing.task.sentence_translation",
    localMode: "auto_local",
    localLabelKey: "llm.routing.source.local_auto",
  },
  {
    key: "articleSummary",
    labelKey: "llm.routing.task.article_summary",
    localMode: "local_llm",
    localLabelKey: "llm.routing.source.local_llm",
  },
  {
    key: "contextualAnalysis",
    labelKey: "llm.routing.task.contextual_analysis",
    localMode: "local_llm",
    localLabelKey: "llm.routing.source.local_llm",
  },
  {
    key: "segmentationTokenization",
    labelKey: "llm.routing.task.segmentation_tokenization",
    localMode: "local_rules",
    localLabelKey: "llm.routing.source.local_rules",
  },
  {
    key: "wordSpelling",
    labelKey: "llm.routing.task.word_spelling",
    localMode: "local_dictionary",
    localLabelKey: "llm.routing.source.local_dictionary",
  },
];

export function defaultRoutingConfig(): TaskModelRoutingConfig {
  return {
    fallbackToLocal: true,
    localAgentWebLookup: false,
    routes: {
      sentenceTranslation: {kind: "local", localMode: "auto_local"},
      articleSummary: {kind: "local", localMode: "local_llm"},
      contextualAnalysis: {kind: "local", localMode: "local_llm"},
      segmentationTokenization: {kind: "local", localMode: "local_rules"},
      wordSpelling: {kind: "local", localMode: "local_dictionary"},
    },
  };
}

export function isCustomRouting(config: TaskModelRoutingConfig): boolean {
  return Object.values(config.routes).some((route) => route.kind === "remote");
}

interface EditorDraft {
  id: string;
  isNew: boolean;
  name: string;
  protocol: RemoteProtocol;
  authMode: RemoteAuthMode;
  apiKey: string;
  baseUrl: string;
  defaultModel: string;
  models: string[];
  reasoningControl: ReasoningControl;
  timeoutSeconds: number;
  maxOutputTokens: number;
  enabled: boolean;
  credentialStatus: RemoteProviderProfile["credentialStatus"];
  credentialHint: string | null;
  oauthClientId: string;
  oauthAuthorizeUrl: string;
  oauthTokenUrl: string;
  oauthDeviceCodeUrl: string;
  oauthScopes: string;
}

function formatFailure(failure: unknown): string {
  if (failure instanceof Error) return failure.message;
  if (failure && typeof failure === "object") {
    const obj = failure as Record<string, unknown>;
    if (typeof obj.detail === "string" && obj.detail) return obj.detail;
    if (typeof obj.message === "string" && obj.message) return obj.message;
  }
  return String(failure);
}

export class RemoteLlmController {
  profiles: RemoteProviderProfile[] = [];
  routing: TaskModelRoutingConfig = defaultRoutingConfig();
  screen: RemoteLlmScreen = "api-profiles";

  private container: HTMLElement | undefined;
  private draft: EditorDraft | undefined;
  private busy = false;
  private statusMessage = "";
  private statusError = false;
  private authSession: ProviderAuthStart | undefined;
  private authTimer: number | undefined;
  private editorReturn: RemoteLlmScreen = "api-profiles";

  constructor(private readonly host: RemoteLlmHost) {}

  async refresh(redraw = true): Promise<void> {
    const [profiles, routing] = await Promise.all([
      engine.listRemoteProviderProfiles(),
      engine.getTaskModelRoutes(),
    ]);
    this.profiles = profiles;
    this.routing = routing;
    this.host.onChanged(this.profiles, this.routing);
    if (redraw) this.draw();
  }

  open(screen: RemoteLlmScreen, profileId?: string): void {
    this.stopAuthPolling();
    this.statusMessage = "";
    this.statusError = false;
    this.screen = screen;
    if (screen === "api-profile-editor") {
      this.editorReturn = "api-profiles";
      const existing = profileId ? this.profiles.find((p) => p.id === profileId) : undefined;
      this.draft = existing ? this.fromProfile(existing) : this.emptyDraft();
    }
    void this.refresh(screen !== "api-profile-editor").catch((failure) => this.host.report(failure));
  }

  mount(container: HTMLElement): void {
    this.container = container;
    this.draw();
  }

  unmount(): void {
    this.stopAuthPolling();
    this.container = undefined;
  }

  private emptyDraft(): EditorDraft {
    const preset = PROTOCOL_PRESETS.openai_compatible;
    return {
      id: "",
      isNew: true,
      name: "",
      protocol: "openai_compatible",
      authMode: "api_key",
      apiKey: "",
      baseUrl: preset.baseUrl,
      defaultModel: preset.defaultModel,
      models: [],
      reasoningControl: "off",
      timeoutSeconds: 20,
      maxOutputTokens: 512,
      enabled: true,
      credentialStatus: "missing",
      credentialHint: null,
      oauthClientId: "",
      oauthAuthorizeUrl: "",
      oauthTokenUrl: "",
      oauthDeviceCodeUrl: "",
      oauthScopes: "",
    };
  }

  private fromProfile(profile: RemoteProviderProfile): EditorDraft {
    return {
      id: profile.id,
      isNew: false,
      name: profile.name,
      protocol: profile.protocol,
      authMode: profile.authMode,
      apiKey: "",
      baseUrl: profile.baseUrl,
      defaultModel: profile.defaultModel,
      models: [...profile.models],
      reasoningControl: profile.reasoningControl,
      timeoutSeconds: Math.round(profile.timeoutMs / 1000),
      maxOutputTokens: profile.maxOutputTokens,
      enabled: profile.enabled,
      credentialStatus: profile.credentialStatus,
      credentialHint: profile.credentialHint ?? null,
      oauthClientId: profile.oauthConfig?.clientId ?? "",
      oauthAuthorizeUrl: profile.oauthConfig?.authorizeUrl ?? "",
      oauthTokenUrl: profile.oauthConfig?.tokenUrl ?? "",
      oauthDeviceCodeUrl: profile.oauthConfig?.deviceCodeUrl ?? "",
      oauthScopes: (profile.oauthConfig?.scopes ?? []).join(" "),
    };
  }

  private stopAuthPolling(): void {
    if (this.authTimer !== undefined) {
      window.clearInterval(this.authTimer);
      this.authTimer = undefined;
    }
    this.authSession = undefined;
  }

  private draw(): void {
    if (!this.container) return;
    if (this.screen === "api-profiles") {
      this.container.innerHTML = this.renderProfiles();
    } else if (this.screen === "api-profile-editor") {
      this.container.innerHTML = this.renderEditor();
    } else {
      this.container.innerHTML = this.renderRouting();
    }
    this.bindEvents();
  }

  private statusClass(status: RemoteProviderProfile["credentialStatus"]): string {
    if (status === "configured" || status === "signed_in") return "llm-status-ok";
    if (status === "expired") return "llm-status-warn";
    return "llm-status-muted";
  }

  private renderProfiles(): string {
    const {t, escape, icon, backButton} = this.host;
    const rows = this.profiles.length
      ? `<div class="card settings-rows llm-profiles-card">${this.profiles.map((profile) => {
          const protoLabel = t(`llm.profile.protocol.${profile.protocol}`);
          const reasoningLabel = t(`llm.profile.reasoning.${profile.reasoningControl}`);
          const statusLabel = t(`llm.profile.status.${profile.credentialStatus}`);
          return `<button type="button" class="setting-link llm-profile-row" data-llm-action="edit-profile" data-profile-id="${escape(profile.id)}">
            <div class="llm-profile-meta">
              <strong>${escape(profile.name)}</strong>
              <small class="llm-profile-sub">${escape(protoLabel)} \u00b7 ${escape(profile.defaultModel)} \u00b7 ${escape(t("llm.profile.reasoning"))}: ${escape(reasoningLabel)}</small>
            </div>
            <span class="llm-profile-status ${this.statusClass(profile.credentialStatus)}">${escape(statusLabel)}</span>
            ${icon("chevron")}
          </button>`;
        }).join("")}</div>`
      : `<div class="card llm-empty-card"><p>${escape(t("llm.profiles.empty"))}</p></div>`;

    return `<header class="page-header"><div class="title-line">
        ${backButton("llm-back", "common.back", "llm-profiles-back")}
        <h1>${escape(t("llm.profiles.title"))}</h1>
      </div></header>
      <div class="llm-workspace">
        ${rows}
        <div class="llm-actions">
          <button type="button" class="primary" data-llm-action="add-profile">${escape(t("llm.profiles.add"))}</button>
          <button type="button" class="accent surface-button" data-llm-action="open-routing">${escape(t("llm.profiles.routing_link"))}</button>
        </div>
      </div>`;
  }

  private renderEditor(): string {
    const {t, escape, backButton} = this.host;
    const draft = this.draft ?? this.emptyDraft();
    const titleKey = draft.isNew ? "llm.profile.create_title" : "llm.profile.editor_title";
    const protocols: RemoteProtocol[] = ["openai_compatible", "anthropic", "gemini"];
    const modelOptions = Array.from(new Set([draft.defaultModel, ...draft.models].filter(Boolean)));
    const statusBanner = this.statusMessage
      ? `<p class="llm-feedback ${this.statusError ? "error" : "llm-status-ok"}" role="status">${escape(this.statusMessage)}</p>`
      : "";

    const credentialBlock = draft.authMode === "api_key"
      ? `<label class="llm-field"><span>${escape(t("llm.profile.api_key"))}</span>
          <input id="llm-api-key" type="password" autocomplete="off" value="${escape(draft.apiKey)}"
            placeholder="${escape(draft.credentialHint ?? t("llm.profile.api_key_placeholder"))}">
        </label>`
      : `<div class="card llm-oauth-box">
          <div class="llm-oauth-header">
            <div>
              <strong>${escape(t("llm.profile.subscription_account"))}</strong>
              <span class="${this.statusClass(draft.credentialStatus)}">${escape(t(`llm.profile.status.${draft.credentialStatus}`))}${draft.credentialHint ? ` \u00b7 ${escape(draft.credentialHint)}` : ""}</span>
            </div>
            <div class="llm-oauth-buttons">
              <button type="button" class="primary" data-llm-action="oauth-start" ${this.busy ? "disabled" : ""}>${escape(t("llm.profile.sign_in"))}</button>
              ${draft.credentialStatus === "signed_in" || draft.credentialStatus === "expired"
                ? `<button type="button" class="surface-button" data-llm-action="oauth-signout" ${this.busy ? "disabled" : ""}>${escape(t("llm.profile.sign_out"))}</button>`
                : ""}
            </div>
          </div>
          ${this.authSession ? `<div class="llm-oauth-session">
            <a href="${escape(this.authSession.authorizeUrl)}" target="_blank" rel="noopener noreferrer">${escape(this.authSession.authorizeUrl)}</a>
            ${this.authSession.userCode ? `<strong class="llm-user-code">${escape(this.authSession.userCode)}</strong>` : ""}
          </div>` : ""}
          <div class="llm-grid-2">
            <label class="llm-field"><span>Client ID</span><input id="llm-oauth-client" type="text" value="${escape(draft.oauthClientId)}"></label>
            <label class="llm-field"><span>Token URL</span><input id="llm-oauth-token" type="url" value="${escape(draft.oauthTokenUrl)}"></label>
            <label class="llm-field"><span>Authorize URL</span><input id="llm-oauth-auth" type="url" value="${escape(draft.oauthAuthorizeUrl)}"></label>
            <label class="llm-field"><span>Device Code URL</span><input id="llm-oauth-device" type="url" value="${escape(draft.oauthDeviceCodeUrl)}"></label>
          </div>
          <label class="llm-field"><span>Scopes</span><input id="llm-oauth-scopes" type="text" value="${escape(draft.oauthScopes)}"></label>
        </div>`;

    return `<header class="page-header"><div class="title-line">
        ${backButton("llm-editor-back", "common.back", "llm-editor-back")}
        <h1>${escape(t(titleKey))}</h1>
      </div></header>
      <div class="llm-workspace llm-editor">
        <div class="llm-grid-2">
          <label class="llm-field"><span>${escape(t("llm.profile.name"))}</span>
            <input id="llm-name" type="text" maxlength="80" value="${escape(draft.name)}">
          </label>
          <label class="llm-field"><span>${escape(t("llm.profile.protocol"))}</span>
            <select id="llm-protocol">
              ${protocols.map((proto) => `<option value="${proto}" ${draft.protocol === proto ? "selected" : ""}>${escape(t(`llm.profile.protocol.${proto}`))}</option>`).join("")}
            </select>
          </label>
        </div>

        <div class="llm-field">
          <span>${escape(t("llm.profile.auth_mode"))}</span>
          <div class="tabs review-tabs llm-auth-tabs" role="tablist">
            <button type="button" role="tab" aria-pressed="${draft.authMode === "api_key"}" data-llm-action="auth-mode" data-auth="api_key">${escape(t("llm.profile.auth.api_key"))}</button>
            <button type="button" role="tab" aria-pressed="${draft.authMode === "subscription_oauth"}" data-llm-action="auth-mode" data-auth="subscription_oauth">${escape(t("llm.profile.auth.subscription_oauth"))}</button>
          </div>
        </div>

        ${credentialBlock}

        <label class="llm-field"><span>${escape(t("llm.profile.base_url"))}</span>
          <input id="llm-base-url" type="url" value="${escape(draft.baseUrl)}">
        </label>

        <div class="llm-model-row">
          <label class="llm-field"><span>${escape(t("llm.profile.default_model"))}</span>
            <input id="llm-default-model" type="text" list="llm-model-list" value="${escape(draft.defaultModel)}">
            <datalist id="llm-model-list">${modelOptions.map((m) => `<option value="${escape(m)}"></option>`).join("")}</datalist>
          </label>
          <button type="button" class="surface-button llm-fetch-btn" data-llm-action="fetch-models" ${this.busy ? "disabled" : ""}>${escape(t("llm.profile.fetch_models"))}</button>
        </div>

        <div class="llm-grid-3">
          <label class="llm-field"><span>${escape(t("llm.profile.reasoning"))}</span>
            <select id="llm-reasoning">
              ${REASONING_LEVELS.map((lvl) => `<option value="${lvl}" ${draft.reasoningControl === lvl ? "selected" : ""}>${escape(t(`llm.profile.reasoning.${lvl}`))}</option>`).join("")}
            </select>
          </label>
          <label class="llm-field"><span>${escape(t("llm.profile.timeout"))}</span>
            <input id="llm-timeout" type="number" min="5" max="120" value="${draft.timeoutSeconds}">
          </label>
          <label class="llm-field"><span>${escape(t("llm.profile.max_tokens"))}</span>
            <input id="llm-max-tokens" type="number" min="64" max="4096" value="${draft.maxOutputTokens}">
          </label>
        </div>

        <div class="card settings-rows llm-enabled-card">
          <label class="setting-toggle daily-switch">
            <span>${escape(t("llm.profile.enabled"))}</span>
            <input id="llm-enabled" type="checkbox" role="switch" ${draft.enabled ? "checked" : ""}>
          </label>
        </div>

        ${statusBanner}

        <div class="llm-editor-actions">
          <div class="llm-editor-actions-left">
            <button type="button" class="accent surface-button" data-llm-action="test-profile" ${this.busy ? "disabled" : ""}>${escape(t("llm.profile.test"))}</button>
            ${draft.isNew ? "" : `<button type="button" class="surface-button cache-danger" data-llm-action="delete-profile" ${this.busy ? "disabled" : ""}>${escape(t("llm.profile.delete"))}</button>`}
          </div>
          <div class="llm-editor-actions-right">
            <button type="button" class="surface-button" data-llm-action="cancel-editor" ${this.busy ? "disabled" : ""}>${escape(t("common.cancel"))}</button>
            <button type="button" class="primary" data-llm-action="save-profile" ${this.busy ? "disabled" : ""}>${escape(t("common.save"))}</button>
          </div>
        </div>
      </div>`;
  }

  private renderRouting(): string {
    const {t, escape, icon, backButton} = this.host;
    const enabledProfiles = this.profiles.filter((p) => p.enabled);

    const rows = TASK_ROUTE_META.map((meta) => {
      const current = this.routing.routes[meta.key] ?? {kind: "local", localMode: meta.localMode};
      const selectedValue = current.kind === "remote" ? `remote:${current.profileId}` : "local";
      const activeProfile = current.kind === "remote"
        ? this.profiles.find((p) => p.id === current.profileId)
        : undefined;
      const modelListId = `llm-route-models-${meta.key}`;
      const modelValue = current.kind === "remote" ? (current.model ?? activeProfile?.defaultModel ?? "") : "";
      const reasoningValue = current.kind === "remote" ? (current.reasoningControl ?? "inherit") : "inherit";
      const options = activeProfile
        ? Array.from(new Set([activeProfile.defaultModel, ...activeProfile.models].filter(Boolean)))
        : [];

      return `<div class="llm-route-row" data-route-task="${meta.key}">
        <strong class="llm-route-label">${escape(t(meta.labelKey))}</strong>
        <div class="llm-route-controls">
          <select class="llm-route-source" data-route-field="source" data-route-task="${meta.key}" aria-label="${escape(t(meta.labelKey))}">
            <option value="local" ${selectedValue === "local" ? "selected" : ""}>${escape(t(meta.localLabelKey))}</option>
            ${enabledProfiles.map((p) => `<option value="remote:${escape(p.id)}" ${selectedValue === `remote:${p.id}` ? "selected" : ""}>${escape(p.name)}</option>`).join("")}
          </select>
          ${current.kind === "remote" ? `
            <input class="llm-route-model" type="text" list="${modelListId}" data-route-field="model" data-route-task="${meta.key}"
              aria-label="${escape(t("llm.routing.model_override"))}" value="${escape(modelValue)}">
            <datalist id="${modelListId}">${options.map((m) => `<option value="${escape(m)}"></option>`).join("")}</datalist>
            <select class="llm-route-reasoning" data-route-field="reasoning" data-route-task="${meta.key}" aria-label="${escape(t("llm.profile.reasoning"))}">
              <option value="inherit" ${reasoningValue === "inherit" ? "selected" : ""}>${escape(t("llm.profile.reasoning.inherit"))}</option>
              ${REASONING_LEVELS.map((lvl) => `<option value="${lvl}" ${reasoningValue === lvl ? "selected" : ""}>${escape(t(`llm.profile.reasoning.${lvl}`))}</option>`).join("")}
            </select>` : ""}
        </div>
      </div>`;
    }).join("");

    return `<header class="page-header"><div class="title-line">
        ${backButton("llm-back", "common.back", "llm-routing-back")}
        <h1>${escape(t("llm.routing.title"))}</h1>
      </div></header>
      <div class="llm-workspace llm-routing-workspace">
        <div class="card settings-rows llm-routing-card">${rows}</div>
        <div class="card settings-rows llm-routing-footer">
          <label class="setting-toggle daily-switch">
            <span>${escape(t("llm.routing.fallback_local"))}</span>
            <input id="llm-fallback-local" type="checkbox" role="switch" ${this.routing.fallbackToLocal ? "checked" : ""}>
          </label>
          <label class="setting-toggle daily-switch">
            <span>${escape(t("llm.local_agent.web_lookup"))}</span>
            <input id="llm-local-agent-web-lookup" type="checkbox" role="switch" ${this.routing.localAgentWebLookup ? "checked" : ""}>
          </label>
          <button type="button" class="setting-link" data-llm-action="open-profiles">
            <strong class="llm-accent-link">${escape(t("llm.routing.manage_profiles"))}</strong>${icon("chevron")}
          </button>
        </div>
      </div>`;
  }

  private readEditorInputs(): void {
    if (!this.draft || !this.container) return;
    const val = (id: string) => this.container!.querySelector<HTMLInputElement | HTMLSelectElement>(`#${id}`)?.value;
    const checked = (id: string) => this.container!.querySelector<HTMLInputElement>(`#${id}`)?.checked;
    const name = val("llm-name");
    if (name !== undefined) this.draft.name = name;
    const apiKey = val("llm-api-key");
    if (apiKey !== undefined) this.draft.apiKey = apiKey;
    const baseUrl = val("llm-base-url");
    if (baseUrl !== undefined) this.draft.baseUrl = baseUrl;
    const defaultModel = val("llm-default-model");
    if (defaultModel !== undefined) this.draft.defaultModel = defaultModel;
    const reasoning = val("llm-reasoning") as ReasoningControl | undefined;
    if (reasoning) this.draft.reasoningControl = reasoning;
    const timeout = Number(val("llm-timeout"));
    if (Number.isFinite(timeout) && timeout > 0) this.draft.timeoutSeconds = timeout;
    const maxTokens = Number(val("llm-max-tokens"));
    if (Number.isFinite(maxTokens) && maxTokens > 0) this.draft.maxOutputTokens = maxTokens;
    const enabled = checked("llm-enabled");
    if (enabled !== undefined) this.draft.enabled = enabled;
    const client = val("llm-oauth-client");
    if (client !== undefined) this.draft.oauthClientId = client;
    const authUrl = val("llm-oauth-auth");
    if (authUrl !== undefined) this.draft.oauthAuthorizeUrl = authUrl;
    const tokenUrl = val("llm-oauth-token");
    if (tokenUrl !== undefined) this.draft.oauthTokenUrl = tokenUrl;
    const deviceUrl = val("llm-oauth-device");
    if (deviceUrl !== undefined) this.draft.oauthDeviceCodeUrl = deviceUrl;
    const scopes = val("llm-oauth-scopes");
    if (scopes !== undefined) this.draft.oauthScopes = scopes;
  }

  private buildProfileInput(draft: EditorDraft): RemoteProviderProfileInput {
    const models = Array.from(new Set([draft.defaultModel.trim(), ...draft.models].filter(Boolean)));
    const scopes = draft.oauthScopes.split(/[\s,]+/).map((s) => s.trim()).filter(Boolean);
    const hasOAuth = draft.authMode === "subscription_oauth" && draft.oauthClientId.trim() && draft.oauthTokenUrl.trim();
    return {
      ...(draft.id ? {id: draft.id} : {}),
      name: draft.name.trim(),
      protocol: draft.protocol,
      authMode: draft.authMode,
      baseUrl: draft.baseUrl.trim(),
      defaultModel: draft.defaultModel.trim(),
      models,
      reasoningControl: draft.reasoningControl,
      timeoutMs: Math.min(120000, Math.max(5000, Math.round(draft.timeoutSeconds * 1000))),
      maxOutputTokens: Math.min(4096, Math.max(64, Math.round(draft.maxOutputTokens))),
      enabled: draft.enabled,
      oauthConfig: hasOAuth ? {
        clientId: draft.oauthClientId.trim(),
        authorizeUrl: draft.oauthAuthorizeUrl.trim() || null,
        tokenUrl: draft.oauthTokenUrl.trim(),
        deviceCodeUrl: draft.oauthDeviceCodeUrl.trim() || null,
        scopes,
      } : null,
    };
  }

  private bindEvents(): void {
    const root = this.container;
    if (!root) return;

    root.querySelectorAll<HTMLElement>("[data-action='llm-back']").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.stopAuthPolling();
        this.host.onBack();
      });
    });

    root.querySelectorAll<HTMLElement>("[data-action='llm-editor-back']").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.stopAuthPolling();
        this.host.onNavigate(this.editorReturn);
      });
    });

    root.querySelectorAll<HTMLElement>("[data-llm-action]").forEach((el) => {
      el.addEventListener("click", () => {
        const action = el.dataset.llmAction;
        if (action === "add-profile") {
          this.host.onNavigate("api-profile-editor");
        } else if (action === "edit-profile") {
          const id = el.dataset.profileId;
          if (id) {
            this.host.onNavigate("api-profile-editor", id);
          }
        } else if (action === "open-routing") {
          this.host.onNavigate("model-routing");
        } else if (action === "open-profiles") {
          this.host.onNavigate("api-profiles");
        } else if (action === "auth-mode" && this.draft) {
          this.readEditorInputs();
          this.draft.authMode = (el.dataset.auth as RemoteAuthMode) ?? "api_key";
          this.draw();
        } else if (action === "cancel-editor") {
          this.stopAuthPolling();
          this.host.onNavigate(this.editorReturn);
        } else if (action === "save-profile") {
          void this.saveEditor();
        } else if (action === "delete-profile") {
          void this.deleteEditorProfile();
        } else if (action === "test-profile") {
          void this.testEditorProfile();
        } else if (action === "fetch-models") {
          void this.fetchModels();
        } else if (action === "oauth-start") {
          void this.startOAuth();
        } else if (action === "oauth-signout") {
          void this.signOutOAuth();
        }
      });
    });

    const protoSelect = root.querySelector<HTMLSelectElement>("#llm-protocol");
    protoSelect?.addEventListener("change", () => {
      if (!this.draft) return;
      this.readEditorInputs();
      const prevPreset = PROTOCOL_PRESETS[this.draft.protocol];
      const next = protoSelect.value as RemoteProtocol;
      const nextPreset = PROTOCOL_PRESETS[next];
      this.draft.protocol = next;
      if (this.draft.isNew || this.draft.baseUrl.trim() === prevPreset.baseUrl) {
        this.draft.baseUrl = nextPreset.baseUrl;
      }
      if (this.draft.isNew || this.draft.defaultModel.trim() === prevPreset.defaultModel) {
        this.draft.defaultModel = nextPreset.defaultModel;
      }
      this.draw();
    });

    const fallbackSwitch = root.querySelector<HTMLInputElement>("#llm-fallback-local");
    fallbackSwitch?.addEventListener("change", () => {
      const next: TaskModelRoutingConfig = {
        fallbackToLocal: fallbackSwitch.checked,
        localAgentWebLookup: Boolean(this.routing.localAgentWebLookup),
        routes: {...this.routing.routes},
      };
      void this.persistRouting(next);
    });

    const webLookupSwitch = root.querySelector<HTMLInputElement>("#llm-local-agent-web-lookup");
    webLookupSwitch?.addEventListener("change", () => {
      const next: TaskModelRoutingConfig = {
        fallbackToLocal: this.routing.fallbackToLocal,
        localAgentWebLookup: webLookupSwitch.checked,
        routes: {...this.routing.routes},
      };
      void this.persistRouting(next);
    });

    root.querySelectorAll<HTMLSelectElement | HTMLInputElement>("[data-route-field]").forEach((ctrl) => {
      ctrl.addEventListener("change", () => {
        const taskKey = ctrl.dataset.routeTask as TaskRouteKey;
        const field = ctrl.dataset.routeField;
        const meta = TASK_ROUTE_META.find((m) => m.key === taskKey);
        if (!meta) return;
        const routes = {...this.routing.routes};
        const prev = routes[taskKey] ?? {kind: "local", localMode: meta.localMode};
        if (field === "source") {
          if (ctrl.value === "local") {
            routes[taskKey] = {kind: "local", localMode: meta.localMode};
          } else if (ctrl.value.startsWith("remote:")) {
            const profileId = ctrl.value.slice("remote:".length);
            const prof = this.profiles.find((p) => p.id === profileId);
            routes[taskKey] = {
              kind: "remote",
              profileId,
              model: prof?.defaultModel,
            };
          }
        } else if (field === "model" && prev.kind === "remote") {
          const val = ctrl.value.trim();
          const nextRoute: TaskRouteSource = {
            kind: "remote",
            profileId: prev.profileId,
            ...(val ? {model: val} : {}),
            ...(prev.reasoningControl ? {reasoningControl: prev.reasoningControl} : {}),
          };
          routes[taskKey] = nextRoute;
        } else if (field === "reasoning" && prev.kind === "remote") {
          const nextRoute: TaskRouteSource = {
            kind: "remote",
            profileId: prev.profileId,
            ...(prev.model ? {model: prev.model} : {}),
            ...(ctrl.value !== "inherit" ? {reasoningControl: ctrl.value as ReasoningControl} : {}),
          };
          routes[taskKey] = nextRoute;
        }
        void this.persistRouting({
          fallbackToLocal: this.routing.fallbackToLocal,
          localAgentWebLookup: Boolean(this.routing.localAgentWebLookup),
          routes,
        });
      });
    });
  }

  private async persistRouting(next: TaskModelRoutingConfig): Promise<void> {
    try {
      this.routing = await engine.saveTaskModelRoutes(next);
      this.host.onChanged(this.profiles, this.routing);
      this.draw();
    } catch (failure) {
      this.host.report(failure);
    }
  }

  private async ensureSavedDraft(): Promise<RemoteProviderProfile> {
    if (!this.draft) throw new Error("missing profile draft");
    const payload = this.buildProfileInput(this.draft);
    const apiKey = this.draft.authMode === "api_key" && this.draft.apiKey.trim()
      ? this.draft.apiKey.trim()
      : undefined;
    const saved = await engine.saveRemoteProviderProfile(payload, apiKey);
    this.draft = this.fromProfile(saved);
    return saved;
  }

  private async saveEditor(): Promise<void> {
    if (!this.draft || this.busy) return;
    this.readEditorInputs();
    this.busy = true;
    this.statusMessage = "";
    this.statusError = false;
    this.draw();
    try {
      await this.ensureSavedDraft();
      await this.refresh();
      this.host.onNavigate(this.editorReturn);
    } catch (failure) {
      this.statusError = true;
      this.statusMessage = formatFailure(failure);
    } finally {
      this.busy = false;
      this.draw();
    }
  }

  private async deleteEditorProfile(): Promise<void> {
    if (!this.draft || this.draft.isNew || this.busy) return;
    this.busy = true;
    this.draw();
    try {
      await engine.deleteRemoteProviderProfile(this.draft.id);
      this.stopAuthPolling();
      await this.refresh();
      this.host.onNavigate("api-profiles");
    } catch (failure) {
      this.statusError = true;
      this.statusMessage = formatFailure(failure);
    } finally {
      this.busy = false;
      this.draw();
    }
  }

  private async testEditorProfile(): Promise<void> {
    if (!this.draft || this.busy) return;
    this.readEditorInputs();
    this.busy = true;
    this.statusError = false;
    this.statusMessage = this.host.t("llm.profile.testing");
    this.draw();
    try {
      const saved = await this.ensureSavedDraft();
      const result = await engine.testRemoteProviderProfile(saved.id, saved.defaultModel || undefined);
      await this.refresh(false);
      if (result.ok && result.structuredOutputVerified) {
        this.statusError = false;
        this.statusMessage = this.host.t("llm.profile.test_ok", {ms: result.latencyMs});
      } else {
        this.statusError = true;
        this.statusMessage = this.host.t("llm.profile.test_failed", {reason: result.error ?? "structured output mismatch"});
      }
    } catch (failure) {
      this.statusError = true;
      this.statusMessage = this.host.t("llm.profile.test_failed", {
        reason: formatFailure(failure),
      });
    } finally {
      this.busy = false;
      this.draw();
    }
  }

  private async fetchModels(): Promise<void> {
    if (!this.draft || this.busy) return;
    this.readEditorInputs();
    this.busy = true;
    this.draw();
    try {
      const saved = await this.ensureSavedDraft();
      const res = await engine.fetchRemoteProviderModels(saved.id);
      if (this.draft) {
        this.draft.models = res.models;
        if (!this.draft.defaultModel && res.models.length) {
          this.draft.defaultModel = res.models[0];
        }
      }
      await this.refresh(false);
    } catch (failure) {
      this.statusError = true;
      this.statusMessage = formatFailure(failure);
    } finally {
      this.busy = false;
      this.draw();
    }
  }

  private async startOAuth(): Promise<void> {
    if (!this.draft || this.busy) return;
    this.readEditorInputs();
    this.busy = true;
    this.statusMessage = "";
    this.statusError = false;
    this.draw();
    try {
      const saved = await this.ensureSavedDraft();
      const started = await engine.startProviderSubscriptionAuth(saved.id);
      this.authSession = started;
      window.open(started.authorizeUrl, "_blank", "noopener,noreferrer");
      this.authTimer = window.setInterval(() => {
        void this.pollOAuth(started.authSessionId);
      }, 1500);
    } catch (failure) {
      this.statusError = true;
      this.statusMessage = formatFailure(failure);
    } finally {
      this.busy = false;
      this.draw();
    }
  }

  private async pollOAuth(sessionId: string): Promise<void> {
    try {
      const res = await engine.pollProviderSubscriptionAuth(sessionId);
      if (res.status === "completed") {
        this.stopAuthPolling();
        if (res.profile) this.draft = this.fromProfile(res.profile);
        await this.refresh();
      } else if (res.status === "expired" || res.status === "failed") {
        this.stopAuthPolling();
        this.statusError = true;
        this.statusMessage = res.error ?? res.status;
        this.draw();
      }
    } catch (failure) {
      this.stopAuthPolling();
      this.statusError = true;
      this.statusMessage = formatFailure(failure);
      this.draw();
    }
  }

  private async signOutOAuth(): Promise<void> {
    if (!this.draft || this.draft.isNew || this.busy) return;
    this.busy = true;
    this.draw();
    try {
      const updated = await engine.signOutProviderSubscription(this.draft.id);
      this.draft = this.fromProfile(updated);
      await this.refresh();
    } catch (failure) {
      this.statusError = true;
      this.statusMessage = formatFailure(failure);
    } finally {
      this.busy = false;
      this.draw();
    }
  }
}
