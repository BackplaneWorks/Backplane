//! Backplane Enterprise per-user permissions, seat-tier gating, org hard-denies,
//! effort caps, ZDR/external-provider filtering, and fail-closed client/host enforcement.
//!
//! Matches the Backplane Enterprise `/v1/policy` and `/v1/me` sync contract
//! (`bp-ent-core::user_policy`, `bp-ent-core::policy`, `bp-ent-api::routes::me`).
//!
//! Precedence (highest to lowest):
//! 1. **Org hard-deny** (`governancePolicy.hardDeniedCapabilities`) — cannot be overridden.
//! 2. **Seat tier ceiling** (`bot_only` vs `enterprise_full`) — bot-only seats cannot bypass full-seat ceilings.
//! 3. **Per-user explicit override** (`allow` / `deny`).
//! 4. **Role default**.
//! 5. **Credential token scopes** (narrowing only).

use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

pub const SETTING_KEY: &str = "enterprise.policy";
pub const INFO_KEY: &str = "enterprise.policy";
pub const INITIAL_SYNC_WAIT: Duration = Duration::from_secs(8);
const CACHE_FILE: &str = "enterprise-policy.json";

static SEQ: AtomicU64 = AtomicU64::new(0);

// ================================================================ Seat tiers

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatTier {
    #[default]
    #[serde(alias = "full")]
    EnterpriseFull,
    BotOnly,
}

impl SeatTier {
    pub fn as_str(self) -> &'static str {
        match self {
            SeatTier::EnterpriseFull => "enterprise_full",
            SeatTier::BotOnly => "bot_only",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SeatTier::EnterpriseFull => "Enterprise Full",
            SeatTier::BotOnly => "Persistent Bot-Only",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SeatTier::EnterpriseFull => {
                "Full Enterprise seat: interactive workspaces, AI models, tools, git, remote machines, cloud workspaces, persistent bots, and governance."
            }
            SeatTier::BotOnly => {
                "Persistent Bot-Only seat: scoped to operating persistent cloud bots and read-only library/board context; interactive shell, file write, git, and admin capabilities are blocked."
            }
        }
    }

}

// =============================================================== Effort caps

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffortCap {
    Low,
    Medium,
    High,
    Max,
}

impl EffortCap {
    pub fn as_str(self) -> &'static str {
        match self {
            EffortCap::Low => "low",
            EffortCap::Medium => "medium",
            EffortCap::High => "high",
            EffortCap::Max => "max",
        }
    }

    pub fn tighter(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        }
    }

    /// Map a Backplane effort level (`""`, `"auto"`, `"default"`, `"off"`, `"none"`, `"minimal"`,
    /// `"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`, `"ultra"`, `"persistent"`) to its corresponding
    /// `EffortCap` tier. Returns `None` for empty/auto/default/off/none/minimal (never exceeds a cap).
    pub fn from_effort_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "auto" | "default" | "off" | "none" | "minimal" => None,
            "low" => Some(EffortCap::Low),
            "medium" | "med" => Some(EffortCap::Medium),
            "high" => Some(EffortCap::High),
            "xhigh" | "max" | "ultra" | "persistent" => Some(EffortCap::Max),
            // Unknown non-empty effort fails closed as Max so it cannot bypass caps.
            _ => Some(EffortCap::Max),
        }
    }
}

// ============================================================ LLM providers

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    Anthropic,
    Openai,
    Google,
    AwsBedrock,
    AzureOpenai,
    SelfHosted,
}

impl LlmProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            LlmProvider::Anthropic => "anthropic",
            LlmProvider::Openai => "openai",
            LlmProvider::Google => "google",
            LlmProvider::AwsBedrock => "aws_bedrock",
            LlmProvider::AzureOpenai => "azure_openai",
            LlmProvider::SelfHosted => "self_hosted",
        }
    }

    pub fn is_external(self) -> bool {
        self != LlmProvider::SelfHosted
    }

    /// Map a Backplane agent provider id (`claude`, `codex`, `antigravity`, `grok`, `muse`,
    /// `opencode`, `pi`, `omp`) and optional pinned `base_url` to its canonical `LlmProvider`.
    /// Returns `None` for third-party external providers outside the core enum (treated as
    /// external hosted providers; blocked when external providers are restricted or not in allowlist).
    pub fn from_agent(agent: &str, base_url: Option<&str>, self_hosted_urls: &[&str]) -> Option<Self> {
        if let Some(url) = base_url.map(str::trim).filter(|u| !u.is_empty()) {
            let norm = url.trim_end_matches('/');
            if self_hosted_urls.iter().any(|u| u.trim_end_matches('/') == norm) {
                return Some(LlmProvider::SelfHosted);
            }
        }
        match agent.trim().to_ascii_lowercase().as_str() {
            "claude" | "anthropic" => Some(LlmProvider::Anthropic),
            "codex" | "openai" => Some(LlmProvider::Openai),
            "antigravity" | "google" | "gemini" => Some(LlmProvider::Google),
            "aws_bedrock" | "bedrock" => Some(LlmProvider::AwsBedrock),
            "azure_openai" | "azure" => Some(LlmProvider::AzureOpenai),
            "self_hosted" | "self-hosted" | "local" => Some(LlmProvider::SelfHosted),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRule {
    pub provider: LlmProvider,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub zdr: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmPolicy {
    #[serde(default)]
    pub providers: Vec<ProviderRule>,
    #[serde(default)]
    pub zdr_required: bool,
    #[serde(default)]
    pub allow_external_mcp: bool,
    #[serde(default)]
    pub monthly_budget_cents: Option<i64>,
}

impl Default for LlmPolicy {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            zdr_required: false,
            allow_external_mcp: true,
            monthly_budget_cents: None,
        }
    }
}

fn yes() -> bool {
    true
}

fn default_allowed_transports() -> Vec<String> {
    vec!["stdio".into(), "http".into(), "sse".into()]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSkillPolicy {
    #[serde(default = "yes")]
    pub allow_user_mcp_servers: bool,
    #[serde(default = "yes")]
    pub require_approval_for_user_mcp: bool,
    #[serde(default = "default_allowed_transports")]
    pub allowed_transports: Vec<String>,
    #[serde(default)]
    pub allowed_remote_hosts: Vec<String>,
    #[serde(default = "yes")]
    pub allow_user_skills: bool,
    #[serde(default = "yes")]
    pub allow_git_skills: bool,
    #[serde(default = "yes")]
    pub require_approval_for_script_skills: bool,
    #[serde(default)]
    pub disabled_bundled_skills: Vec<String>,
}

impl Default for McpSkillPolicy {
    fn default() -> Self {
        Self {
            allow_user_mcp_servers: true,
            require_approval_for_user_mcp: true,
            allowed_transports: default_allowed_transports(),
            allowed_remote_hosts: Vec::new(),
            allow_user_skills: true,
            allow_git_skills: true,
            require_approval_for_script_skills: true,
            disabled_bundled_skills: Vec::new(),
        }
    }
}

impl McpSkillPolicy {
    pub fn transport_allowed(&self, transport: &str) -> bool {
        let t = transport.trim().to_ascii_lowercase();
        self.allowed_transports.iter().any(|a| a.eq_ignore_ascii_case(&t))
    }

    pub fn remote_host_allowed(&self, host: &str) -> bool {
        if self.allowed_remote_hosts.is_empty() {
            return true;
        }
        host_matches_list(host, &self.allowed_remote_hosts)
    }

    pub fn bundled_skill_disabled(&self, slug: &str) -> bool {
        let s = slug.trim().to_ascii_lowercase();
        self.disabled_bundled_skills
            .iter()
            .any(|d| d.trim().eq_ignore_ascii_case(&s))
    }
}

// ============================================================== Capabilities

/// Complete 44-capability taxonomy matching `bp-ent-core::user_policy::Capability`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Capability {
    // --- AI Providers & Models ---
    #[serde(rename = "ai.llm.use")]
    AiLlmUse,
    #[serde(rename = "ai.models.high_effort")]
    AiModelsHighEffort,
    #[serde(rename = "ai.models.external_providers")]
    AiModelsExternalProviders,

    // --- Tools & Execution ---
    #[serde(rename = "tools.shell.exec")]
    ToolsShellExec,
    #[serde(rename = "tools.files.write")]
    ToolsFilesWrite,
    #[serde(rename = "tools.files.delete")]
    ToolsFilesDelete,
    #[serde(rename = "tools.mcp.use")]
    ToolsMcpUse,
    #[serde(rename = "tools.mcp.register_personal")]
    ToolsMcpRegisterPersonal,
    #[serde(rename = "tools.skills.run")]
    ToolsSkillsRun,
    #[serde(rename = "tools.skills.install")]
    ToolsSkillsInstall,
    #[serde(rename = "tools.web.search")]
    ToolsWebSearch,
    #[serde(rename = "tools.web.fetch")]
    ToolsWebFetch,

    // --- Git & Code Governance ---
    #[serde(rename = "git.repo.read")]
    GitRepoRead,
    #[serde(rename = "git.push")]
    GitPush,
    #[serde(rename = "git.force_push")]
    GitForcePush,
    #[serde(rename = "git.branch.merge")]
    GitBranchMerge,
    #[serde(rename = "git.pr.create")]
    GitPrCreate,

    // --- Machines, Remote & Cloud Compute ---
    #[serde(rename = "machines.pair")]
    MachinesPair,
    #[serde(rename = "machines.remote_far")]
    MachinesRemoteFar,
    #[serde(rename = "machines.remote_browser")]
    MachinesRemoteBrowser,
    #[serde(rename = "compute.vm.use")]
    ComputeVmUse,
    #[serde(rename = "compute.vm.manage")]
    ComputeVmManage,
    #[serde(rename = "compute.bots.operate")]
    ComputeBotsOperate,
    #[serde(rename = "compute.bots.manage")]
    ComputeBotsManage,
    #[serde(rename = "compute.bots.grant")]
    ComputeBotsGrant,

    // --- Data, Secrets & Collaboration ---
    #[serde(rename = "collab.rooms.use")]
    CollabRoomsUse,
    #[serde(rename = "collab.files.share_external")]
    CollabFilesShareExternal,
    #[serde(rename = "secrets.read")]
    SecretsRead,
    #[serde(rename = "secrets.inject")]
    SecretsInject,
    #[serde(rename = "secrets.manage")]
    SecretsManage,

    // --- Hardware, Orders & Org Admin ---
    #[serde(rename = "parts.read")]
    PartsRead,
    #[serde(rename = "parts.write")]
    PartsWrite,
    #[serde(rename = "parts.release")]
    PartsRelease,
    #[serde(rename = "boards.read")]
    BoardsRead,
    #[serde(rename = "boards.comment")]
    BoardsComment,
    #[serde(rename = "boards.write")]
    BoardsWrite,
    #[serde(rename = "orders.read")]
    OrdersRead,
    #[serde(rename = "orders.write")]
    OrdersWrite,
    #[serde(rename = "orders.approve")]
    OrdersApprove,
    #[serde(rename = "mail.manage")]
    MailManage,
    #[serde(rename = "audit.read")]
    AuditRead,
    #[serde(rename = "audit.export")]
    AuditExport,
    #[serde(rename = "billing.manage")]
    BillingManage,
    #[serde(rename = "admin.manage")]
    AdminManage,
}

impl Capability {
    pub const ALL: [Capability; 44] = [
        Capability::AiLlmUse,
        Capability::AiModelsHighEffort,
        Capability::AiModelsExternalProviders,
        Capability::ToolsShellExec,
        Capability::ToolsFilesWrite,
        Capability::ToolsFilesDelete,
        Capability::ToolsMcpUse,
        Capability::ToolsMcpRegisterPersonal,
        Capability::ToolsSkillsRun,
        Capability::ToolsSkillsInstall,
        Capability::ToolsWebSearch,
        Capability::ToolsWebFetch,
        Capability::GitRepoRead,
        Capability::GitPush,
        Capability::GitForcePush,
        Capability::GitBranchMerge,
        Capability::GitPrCreate,
        Capability::MachinesPair,
        Capability::MachinesRemoteFar,
        Capability::MachinesRemoteBrowser,
        Capability::ComputeVmUse,
        Capability::ComputeVmManage,
        Capability::ComputeBotsOperate,
        Capability::ComputeBotsManage,
        Capability::ComputeBotsGrant,
        Capability::CollabRoomsUse,
        Capability::CollabFilesShareExternal,
        Capability::SecretsRead,
        Capability::SecretsInject,
        Capability::SecretsManage,
        Capability::PartsRead,
        Capability::PartsWrite,
        Capability::PartsRelease,
        Capability::BoardsRead,
        Capability::BoardsComment,
        Capability::BoardsWrite,
        Capability::OrdersRead,
        Capability::OrdersWrite,
        Capability::OrdersApprove,
        Capability::MailManage,
        Capability::AuditRead,
        Capability::AuditExport,
        Capability::BillingManage,
        Capability::AdminManage,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Capability::AiLlmUse => "ai.llm.use",
            Capability::AiModelsHighEffort => "ai.models.high_effort",
            Capability::AiModelsExternalProviders => "ai.models.external_providers",
            Capability::ToolsShellExec => "tools.shell.exec",
            Capability::ToolsFilesWrite => "tools.files.write",
            Capability::ToolsFilesDelete => "tools.files.delete",
            Capability::ToolsMcpUse => "tools.mcp.use",
            Capability::ToolsMcpRegisterPersonal => "tools.mcp.register_personal",
            Capability::ToolsSkillsRun => "tools.skills.run",
            Capability::ToolsSkillsInstall => "tools.skills.install",
            Capability::ToolsWebSearch => "tools.web.search",
            Capability::ToolsWebFetch => "tools.web.fetch",
            Capability::GitRepoRead => "git.repo.read",
            Capability::GitPush => "git.push",
            Capability::GitForcePush => "git.force_push",
            Capability::GitBranchMerge => "git.branch.merge",
            Capability::GitPrCreate => "git.pr.create",
            Capability::MachinesPair => "machines.pair",
            Capability::MachinesRemoteFar => "machines.remote_far",
            Capability::MachinesRemoteBrowser => "machines.remote_browser",
            Capability::ComputeVmUse => "compute.vm.use",
            Capability::ComputeVmManage => "compute.vm.manage",
            Capability::ComputeBotsOperate => "compute.bots.operate",
            Capability::ComputeBotsManage => "compute.bots.manage",
            Capability::ComputeBotsGrant => "compute.bots.grant",
            Capability::CollabRoomsUse => "collab.rooms.use",
            Capability::CollabFilesShareExternal => "collab.files.share_external",
            Capability::SecretsRead => "secrets.read",
            Capability::SecretsInject => "secrets.inject",
            Capability::SecretsManage => "secrets.manage",
            Capability::PartsRead => "parts.read",
            Capability::PartsWrite => "parts.write",
            Capability::PartsRelease => "parts.release",
            Capability::BoardsRead => "boards.read",
            Capability::BoardsComment => "boards.comment",
            Capability::BoardsWrite => "boards.write",
            Capability::OrdersRead => "orders.read",
            Capability::OrdersWrite => "orders.write",
            Capability::OrdersApprove => "orders.approve",
            Capability::MailManage => "mail.manage",
            Capability::AuditRead => "audit.read",
            Capability::AuditExport => "audit.export",
            Capability::BillingManage => "billing.manage",
            Capability::AdminManage => "admin.manage",
        }
    }


    pub fn label(self) -> &'static str {
        match self {
            Capability::AiLlmUse => "Use AI Models",
            Capability::AiModelsHighEffort => "High / Max Reasoning Effort",
            Capability::AiModelsExternalProviders => "External Hosted LLM Providers",
            Capability::ToolsShellExec => "Shell & Command Execution",
            Capability::ToolsFilesWrite => "Workspace File Write",
            Capability::ToolsFilesDelete => "Workspace File Delete",
            Capability::ToolsMcpUse => "Use Approved MCP Servers",
            Capability::ToolsMcpRegisterPersonal => "Register Personal MCP Servers",
            Capability::ToolsSkillsRun => "Run Custom Skills",
            Capability::ToolsSkillsInstall => "Install Custom Skills",
            Capability::ToolsWebSearch => "Web Search",
            Capability::ToolsWebFetch => "Web Fetch & Browsing",
            Capability::GitRepoRead => "Repository Read & Clone",
            Capability::GitPush => "Git Push",
            Capability::GitForcePush => "Git Force-Push",
            Capability::GitBranchMerge => "Branch Merge",
            Capability::GitPrCreate => "Pull Request Creation",
            Capability::MachinesPair => "Machine Pairing",
            Capability::MachinesRemoteFar => "Remote /far Machine Access",
            Capability::MachinesRemoteBrowser => "Remote Browser Sessions",
            Capability::ComputeVmUse => "Use Cloud Workspaces / MicroVMs",
            Capability::ComputeVmManage => "Manage Cloud Workspaces / MicroVMs",
            Capability::ComputeBotsOperate => "Operate Persistent Cloud Bots",
            Capability::ComputeBotsManage => "Manage Shared Org Bots",
            Capability::ComputeBotsGrant => "Grant Bot Capabilities",
            Capability::CollabRoomsUse => "Shared Rooms & Swarms",
            Capability::CollabFilesShareExternal => "External File & Artifact Sharing",
            Capability::SecretsRead => "Read Vault & Role Secrets",
            Capability::SecretsInject => "Inject Secrets Into Commands",
            Capability::SecretsManage => "Manage Org Secrets",
            Capability::PartsRead => "Read Part Library",
            Capability::PartsWrite => "Edit Draft Parts",
            Capability::PartsRelease => "Release Parts",
            Capability::BoardsRead => "Read Boards & Designs",
            Capability::BoardsComment => "Comment on Boards",
            Capability::BoardsWrite => "Edit Boards & ECOs",
            Capability::OrdersRead => "Read Orders",
            Capability::OrdersWrite => "Draft Orders & Quotes",
            Capability::OrdersApprove => "Approve Purchase Orders",
            Capability::MailManage => "Manage Order Mailboxes",
            Capability::AuditRead => "Read Audit Logs",
            Capability::AuditExport => "Export Audit Logs",
            Capability::BillingManage => "Manage Billing & Seats",
            Capability::AdminManage => "Organization Administration",
        }
    }

    pub fn legacy_scope(self) -> Option<&'static str> {
        Some(match self {
            Capability::PartsRead => "parts:read",
            Capability::PartsWrite => "parts:write",
            Capability::PartsRelease => "parts:release",
            Capability::BoardsRead => "boards:read",
            Capability::BoardsComment => "boards:comment",
            Capability::BoardsWrite => "boards:write",
            Capability::OrdersRead => "orders:read",
            Capability::OrdersWrite => "orders:write",
            Capability::OrdersApprove => "orders:approve",
            Capability::MailManage => "mail:manage",
            Capability::BillingManage => "billing:manage",
            Capability::ComputeVmUse => "vm:use",
            Capability::ComputeVmManage => "vm:manage",
            Capability::AiLlmUse => "llm:use",
            Capability::AdminManage => "admin:manage",
            Capability::AuditRead => "audit:read",
            Capability::SecretsRead => "secrets:read",
            Capability::SecretsManage => "secrets:manage",
            Capability::ComputeBotsManage => "bots:manage",
            Capability::ComputeBotsOperate => "bots:operate",
            Capability::ComputeBotsGrant => "bots:grant",
            _ => return None,
        })
    }

    /// Capabilities allowed on the persistent bot-only seat tier.
    /// Everything else requires `SeatTier::EnterpriseFull`.
    pub fn bot_only_allowed(self) -> bool {
        matches!(
            self,
            Capability::AiLlmUse
                | Capability::ComputeBotsOperate
                | Capability::ComputeVmUse
                | Capability::CollabRoomsUse
                | Capability::PartsRead
                | Capability::BoardsRead
        )
    }

    pub fn requires_full_seat(self) -> bool {
        !self.bot_only_allowed()
    }

    /// Baseline default granted by each Enterprise role (matches `bp-ent-core::user_policy` + `rbac`).
    pub fn role_default(role: &str, cap: Capability) -> bool {
        match role.trim().to_ascii_lowercase().as_str() {
            "org_admin" | "admin" | "owner" => true,
            "engineer" | "member" => matches!(
                cap,
                Capability::PartsRead
                    | Capability::PartsWrite
                    | Capability::BoardsRead
                    | Capability::BoardsComment
                    | Capability::BoardsWrite
                    | Capability::OrdersRead
                    | Capability::OrdersWrite
                    | Capability::ComputeVmUse
                    | Capability::AiLlmUse
                    | Capability::SecretsRead
                    | Capability::ComputeBotsOperate
                    | Capability::AiModelsHighEffort
                    | Capability::AiModelsExternalProviders
                    | Capability::ToolsShellExec
                    | Capability::ToolsFilesWrite
                    | Capability::ToolsFilesDelete
                    | Capability::ToolsMcpUse
                    | Capability::ToolsMcpRegisterPersonal
                    | Capability::ToolsSkillsRun
                    | Capability::ToolsSkillsInstall
                    | Capability::ToolsWebSearch
                    | Capability::ToolsWebFetch
                    | Capability::GitRepoRead
                    | Capability::GitPush
                    | Capability::GitBranchMerge
                    | Capability::GitPrCreate
                    | Capability::MachinesPair
                    | Capability::MachinesRemoteFar
                    | Capability::MachinesRemoteBrowser
                    | Capability::CollabRoomsUse
                    | Capability::SecretsInject
            ),
            "librarian" => matches!(
                cap,
                Capability::PartsRead
                    | Capability::PartsWrite
                    | Capability::PartsRelease
                    | Capability::BoardsRead
                    | Capability::BoardsComment
                    | Capability::ComputeVmUse
                    | Capability::AiLlmUse
                    | Capability::SecretsRead
                    | Capability::AiModelsExternalProviders
                    | Capability::ToolsFilesWrite
                    | Capability::ToolsMcpUse
                    | Capability::ToolsSkillsRun
                    | Capability::ToolsWebSearch
                    | Capability::ToolsWebFetch
                    | Capability::GitRepoRead
                    | Capability::GitPush
                    | Capability::GitPrCreate
                    | Capability::MachinesPair
                    | Capability::CollabRoomsUse
            ),
            "purchasing" => matches!(
                cap,
                Capability::PartsRead
                    | Capability::BoardsRead
                    | Capability::BoardsComment
                    | Capability::OrdersRead
                    | Capability::OrdersWrite
                    | Capability::OrdersApprove
                    | Capability::MailManage
                    | Capability::SecretsRead
                    | Capability::ToolsMcpUse
                    | Capability::ToolsWebSearch
                    | Capability::ToolsWebFetch
                    | Capability::CollabRoomsUse
            ),
            "external_reviewer" => matches!(cap, Capability::BoardsRead | Capability::BoardsComment),
            // Unknown role fails closed.
            _ => false,
        }
    }
}

// =================================================== Wire policy structures

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideState {
    Inherit,
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideDecision {
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionSource {
    OrgHardDeny,
    SeatTier,
    UserOverrideDeny,
    UserOverrideAllow,
    RoleDefault,
    TokenScope,
    #[serde(other)]
    PolicyUnavailable,
}

impl ResolutionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ResolutionSource::OrgHardDeny => "org_hard_deny",
            ResolutionSource::SeatTier => "seat_tier",
            ResolutionSource::UserOverrideDeny => "user_override_deny",
            ResolutionSource::UserOverrideAllow => "user_override_allow",
            ResolutionSource::RoleDefault => "role_default",
            ResolutionSource::TokenScope => "token_scope",
            ResolutionSource::PolicyUnavailable => "policy_unavailable",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrgGovernancePolicy {
    #[serde(default)]
    pub hard_denied_capabilities: Vec<Capability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_effort: Option<EffortCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_spend_cap_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_token_cap: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_compute_credit_cap: Option<i64>,
    #[serde(default)]
    pub mcp_allowlist: Vec<String>,
    #[serde(default)]
    pub mcp_denylist: Vec<String>,
    #[serde(default)]
    pub web_domain_allowlist: Vec<String>,
    #[serde(default)]
    pub web_domain_denylist: Vec<String>,
}

impl OrgGovernancePolicy {
    pub fn is_hard_denied(&self, cap: Capability) -> bool {
        self.hard_denied_capabilities.contains(&cap)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.hard_denied_capabilities.contains(&Capability::AdminManage) {
            return Err("governancePolicy cannot hard-deny admin.manage".into());
        }
        for (name, val) in [
            ("monthlySpendCapCents", self.monthly_spend_cap_cents),
            ("monthlyTokenCap", self.monthly_token_cap),
            ("monthlyComputeCreditCap", self.monthly_compute_credit_cap),
        ] {
            if matches!(val, Some(v) if v < 0) {
                return Err(format!("governancePolicy.{name} cannot be negative"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveCapability {
    pub id: Capability,
    pub allowed: bool,
    pub source: ResolutionSource,
    pub state: OverrideState,
    pub role_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_override: Option<OverrideDecision>,
    #[serde(default)]
    pub org_hard_denied: bool,
    #[serde(default)]
    pub seat_tier_blocked: bool,
    #[serde(default)]
    pub explanation: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveConstraints {
    #[serde(default)]
    pub allowed_providers: Vec<LlmProvider>,
    #[serde(default)]
    pub allowed_models: Option<Vec<String>>,
    #[serde(default)]
    pub max_effort: Option<EffortCap>,
    #[serde(default)]
    pub monthly_spend_cap_cents: Option<i64>,
    #[serde(default)]
    pub monthly_token_cap: Option<i64>,
    #[serde(default)]
    pub monthly_compute_credit_cap: Option<i64>,
    #[serde(default)]
    pub mcp_allowlist: Option<Vec<String>>,
    #[serde(default)]
    pub mcp_denylist: Vec<String>,
    #[serde(default)]
    pub web_domain_allowlist: Option<Vec<String>>,
    #[serde(default)]
    pub web_domain_denylist: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveUserPolicy {
    pub role: String,
    pub seat_tier: SeatTier,
    #[serde(default)]
    pub capabilities: Vec<EffectiveCapability>,
    #[serde(default)]
    pub allowed_capabilities: Vec<Capability>,
    #[serde(default)]
    pub effective_permissions: Vec<String>,
    #[serde(default)]
    pub constraints: EffectiveConstraints,
}

/// Wire response from `GET /v1/policy`.
/// Backward-compatible with older Enterprise servers that omit `seatTier`, `governancePolicy`,
/// `effectivePolicy`, or `mcpSkillPolicy`, while failing closed if any present field is corrupted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyResponse {
    #[serde(default)]
    pub llm_policy: Option<LlmPolicy>,
    #[serde(default)]
    pub mcp_skill_policy: Option<McpSkillPolicy>,
    #[serde(default)]
    pub seat_tier: Option<SeatTier>,
    #[serde(default)]
    pub governance_policy: Option<OrgGovernancePolicy>,
    #[serde(default)]
    pub effective_policy: Option<EffectiveUserPolicy>,
}

/// Policy hints parsed from `GET /v1/me`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MePolicyHints {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub seat_tier: Option<SeatTier>,
    #[serde(default)]
    pub effective_capabilities: Option<Vec<Capability>>,
    #[serde(default)]
    pub override_count: Option<usize>,
}

/// Fail-closed parser for `GET /v1/me` policy fields.
/// Older servers omitting `seatTier`/`effectiveCapabilities` succeed with `None`.
/// Corrupted/invalid values for present fields fail closed with `Err`.
pub fn parse_me_hints(v: &Value) -> Result<MePolicyHints, String> {
    if !v.is_object() {
        return Err("Enterprise /v1/me response is not a JSON object".into());
    }
    let role = v["role"].as_str().unwrap_or("").trim().to_string();
    let scopes = match v.get("scopes") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "Enterprise /v1/me scopes contains non-string entry".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("Enterprise /v1/me scopes is malformed".into()),
    };
    let seat_tier = match v.get("seatTier") {
        None | Some(Value::Null) => None,
        Some(val) => Some(
            serde_json::from_value::<SeatTier>(val.clone())
                .map_err(|e| format!("Enterprise /v1/me seatTier is unreadable: {e}"))?,
        ),
    };
    let effective_capabilities = match v.get("effectiveCapabilities") {
        None | Some(Value::Null) => None,
        Some(val) => Some(
            serde_json::from_value::<Vec<Capability>>(val.clone())
                .map_err(|e| format!("Enterprise /v1/me effectiveCapabilities is unreadable: {e}"))?,
        ),
    };
    let override_count = v.get("overrideCount").and_then(Value::as_u64).map(|n| n as usize);
    Ok(MePolicyHints {
        role,
        scopes,
        seat_tier,
        effective_capabilities,
        override_count,
    })
}

/// Fail-closed parser for `GET /v1/policy` JSON body.
pub fn parse_policy_response(body: &str) -> Result<PolicyResponse, String> {
    let raw: Value = serde_json::from_str(body)
        .map_err(|e| format!("Enterprise /v1/policy JSON is unreadable: {e}"))?;
    if !raw.is_object() {
        return Err("Enterprise /v1/policy response must be a JSON object".into());
    }
    let resp: PolicyResponse = serde_json::from_value(raw)
        .map_err(|e| format!("Enterprise /v1/policy schema is invalid (fail-closed): {e}"))?;
    if let Some(ref gov) = resp.governance_policy {
        gov.validate()?;
    }
    Ok(resp)
}

// ====================================================== Resolved policy

/// Complete resolved policy enforced on this hub.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPolicy {
    pub seat_tier: SeatTier,
    pub role: String,
    pub llm_policy: LlmPolicy,
    pub mcp_skill_policy: McpSkillPolicy,
    pub governance_policy: OrgGovernancePolicy,
    pub effective: EffectiveUserPolicy,
    /// True when synthesized for an older Enterprise server lacking `/v1/policy` or `effectivePolicy`.
    #[serde(default)]
    pub legacy_compat: bool,
    #[serde(default)]
    pub synced_at_ms: u64,
    #[serde(default)]
    pub privilege_dropped: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub privilege_drop_note: String,
}

fn tighter_cap(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn intersect_allowlist(org: &[String], user: Option<&[String]>) -> Option<Vec<String>> {
    match (org.is_empty(), user) {
        (true, None) => None,
        (true, Some(u)) => Some(u.to_vec()),
        (false, None) => Some(org.to_vec()),
        (false, Some(u)) => {
            let set: BTreeSet<&String> = org.iter().collect();
            Some(u.iter().filter(|x| set.contains(*x)).cloned().collect())
        }
    }
}

fn union_denylist(org: &[String], user: &[String]) -> Vec<String> {
    let mut set: BTreeSet<String> = org.iter().cloned().collect();
    set.extend(user.iter().cloned());
    set.into_iter().collect()
}

fn scope_allows(scopes: &[String], cap: Capability) -> bool {
    if scopes.is_empty() || scopes.iter().any(|s| s == "*") {
        return true;
    }
    match cap.legacy_scope() {
        Some(sc) => scopes.iter().any(|s| s == sc),
        None => true,
    }
}

/// Resolve an authoritative, defense-in-depth `ResolvedPolicy` from `/v1/me` and `/v1/policy`.
///
/// Always re-enforces org hard-denies, `bot_only` seat-tier ceilings, ZDR provider filtering,
/// `ai.models.external_providers`, and tighter org effort/quota caps locally.
pub fn resolve_policy(
    me: Option<&MePolicyHints>,
    policy_resp: Option<&PolicyResponse>,
    now_ms: u64,
) -> ResolvedPolicy {
    let llm_policy = policy_resp
        .and_then(|p| p.llm_policy.clone())
        .unwrap_or_default();
    let mcp_skill_policy = policy_resp
        .and_then(|p| p.mcp_skill_policy.clone())
        .unwrap_or_default();
    let governance_policy = policy_resp
        .and_then(|p| p.governance_policy.clone())
        .unwrap_or_default();

    // Seat tier: BotOnly anywhere wins (fail-closed narrowing).
    let seat_tier = [
        policy_resp.and_then(|p| p.seat_tier),
        policy_resp.and_then(|p| p.effective_policy.as_ref().map(|e| e.seat_tier)),
        me.and_then(|m| m.seat_tier),
    ]
    .into_iter()
    .flatten()
    .fold(SeatTier::EnterpriseFull, |acc, next| {
        if acc == SeatTier::BotOnly || next == SeatTier::BotOnly {
            SeatTier::BotOnly
        } else {
            SeatTier::EnterpriseFull
        }
    });

    let raw_role = policy_resp
        .and_then(|p| p.effective_policy.as_ref().map(|e| e.role.as_str()))
        .filter(|r| !r.is_empty())
        .or_else(|| me.map(|m| m.role.as_str()).filter(|r| !r.is_empty()))
        .unwrap_or("");
    // Legacy servers that didn't emit a role or used "member" default to "engineer" for backward compat.
    let legacy_compat = policy_resp.and_then(|p| p.effective_policy.as_ref()).is_none();
    let has_restrictive_llm = policy_resp
        .and_then(|p| p.llm_policy.as_ref())
        .is_some_and(|lp| !lp.providers.is_empty() || lp.zdr_required || lp.monthly_budget_cents.is_some());
    // When the connected Enterprise server has not enabled per-user governance or restrictive
    // policies at all (e.g. 404 /v1/policy or empty legacy payload with unrestricted scopes),
    // treat capabilities as unrestricted rather than blocking local development.
    let unrestricted_legacy = policy_resp.map_or(true, |p| {
        p.effective_policy.is_none()
            && p.governance_policy.is_none()
            && !has_restrictive_llm
            && p.mcp_skill_policy.is_none()
            && p.seat_tier.is_none()
    }) && me.map_or(true, |m| {
        m.seat_tier.is_none()
            && m.effective_capabilities.is_none()
            && (m.scopes.is_empty() || m.scopes.iter().any(|s| s == "*"))
    });
    let role = if raw_role.is_empty() && legacy_compat {
        "engineer".to_string()
    } else if raw_role.eq_ignore_ascii_case("member") {
        "engineer".to_string()
    } else {
        raw_role.to_string()
    };

    let scopes = me.map(|m| m.scopes.as_slice()).unwrap_or(&[]);

    // Map server-provided capabilities if available.
    let server_eff = policy_resp.and_then(|p| p.effective_policy.as_ref());
    let server_cap_map: BTreeMap<Capability, &EffectiveCapability> = server_eff
        .map(|e| e.capabilities.iter().map(|c| (c.id, c)).collect())
        .unwrap_or_default();
    let server_allowed_set: Option<BTreeSet<Capability>> = server_eff
        .map(|e| e.allowed_capabilities.iter().copied().collect())
        .or_else(|| {
            me.and_then(|m| m.effective_capabilities.as_ref())
                .map(|caps| caps.iter().copied().collect())
        });

    let mut capabilities = Vec::with_capacity(Capability::ALL.len());
    let mut allowed_capabilities = Vec::new();
    let mut effective_permissions = Vec::new();

    for cap in Capability::ALL {
        let role_default = Capability::role_default(&role, cap);
        let srv = server_cap_map.get(&cap).copied();
        let org_hard_denied = governance_policy.is_hard_denied(cap)
            || srv.is_some_and(|c| c.org_hard_denied);
        let seat_tier_blocked = (seat_tier == SeatTier::BotOnly && cap.requires_full_seat())
            || srv.is_some_and(|c| c.seat_tier_blocked);
        let user_override = srv.and_then(|c| c.user_override);
        let state = srv.map(|c| c.state).unwrap_or(OverrideState::Inherit);

        let (mut allowed, mut source, mut explanation) = if org_hard_denied {
            (
                false,
                ResolutionSource::OrgHardDeny,
                if user_override == Some(OverrideDecision::Allow) {
                    "Denied by organization hard-deny policy (overrides per-user Allow).".to_string()
                } else {
                    "Denied by organization hard-deny policy.".to_string()
                },
            )
        } else if seat_tier_blocked {
            (
                false,
                ResolutionSource::SeatTier,
                "Requires Enterprise Full seat tier; blocked on Persistent Bot-Only seat.".to_string(),
            )
        } else if let Some(c) = srv {
            let allow = c.allowed
                && server_allowed_set
                    .as_ref()
                    .map_or(true, |set| set.contains(&cap));
            let expl = if !c.explanation.is_empty() {
                c.explanation.clone()
            } else if allow {
                format!("Allowed by organization policy ({}).", c.source.as_str())
            } else {
                format!("Denied by organization policy ({}).", c.source.as_str())
            };
            (allow, c.source, expl)
        } else if let Some(ref allow_set) = server_allowed_set {
            let allow = allow_set.contains(&cap);
            let expl = if allow {
                "Allowed by effective enterprise policy.".to_string()
            } else {
                "Denied by effective enterprise policy.".to_string()
            };
            (
                allow,
                if allow == role_default {
                    ResolutionSource::RoleDefault
                } else if allow {
                    ResolutionSource::UserOverrideAllow
                } else {
                    ResolutionSource::UserOverrideDeny
                },
                expl,
            )
        } else if unrestricted_legacy {
            (
                true,
                ResolutionSource::RoleDefault,
                "Allowed (Enterprise server has not enabled per-user governance policy).".to_string(),
            )
        } else {
            // Backward-compatible synthesis from role defaults when server predates effectivePolicy.
            (
                role_default,
                ResolutionSource::RoleDefault,
                if role_default {
                    format!("Inherited as allowed from {role} role default.")
                } else {
                    format!("Inherited as denied from {role} role default.")
                },
            )
        };

        // The two requests can straddle a permission change. Require both
        // snapshots to grant access until the next consistent refresh.
        if allowed && me.and_then(|m| m.effective_capabilities.as_ref())
            .is_some_and(|caps| !caps.contains(&cap))
        {
            allowed = false;
            source = ResolutionSource::PolicyUnavailable;
            explanation = "Account permissions changed. Refresh Enterprise to check access.".into();
        }

        // Token scope narrowing (never widens).
        if allowed && !scope_allows(scopes, cap) {
            allowed = false;
            source = ResolutionSource::TokenScope;
            explanation = format!(
                "Narrowed by credential token scope (missing `{}`).",
                cap.legacy_scope().unwrap_or("")
            );
        }

        if allowed {
            allowed_capabilities.push(cap);
            if let Some(sc) = cap.legacy_scope() {
                effective_permissions.push(sc.to_string());
            }
        }

        capabilities.push(EffectiveCapability {
            id: cap,
            allowed,
            source,
            state,
            role_default,
            user_override,
            org_hard_denied,
            seat_tier_blocked,
            explanation,
        });
    }

    // Re-compute effective constraints with defense-in-depth tightening.
    let external_providers_allowed =
        allowed_capabilities.contains(&Capability::AiModelsExternalProviders);
    let org_providers: Vec<LlmProvider> = llm_policy
        .providers
        .iter()
        .filter(|r| !llm_policy.zdr_required || r.zdr)
        .map(|r| r.provider)
        .filter(|p| external_providers_allowed || *p == LlmProvider::SelfHosted)
        .collect();

    let base_constraints = server_eff.map(|e| &e.constraints);
    let allowed_providers = match base_constraints {
        Some(c) if !c.allowed_providers.is_empty() || !org_providers.is_empty() => {
            // If server supplied effective constraints, intersect with org_providers so
            // ZDR and external_providers restrictions can never be widened.
            let mut out: Vec<LlmProvider> = c
                .allowed_providers
                .iter()
                .copied()
                .filter(|p| org_providers.contains(p))
                .collect();
            out.dedup();
            out
        }
        _ => org_providers,
    };

    let org_spend_cap = tighter_cap(
        llm_policy.monthly_budget_cents,
        governance_policy.monthly_spend_cap_cents,
    );

    let constraints = EffectiveConstraints {
        allowed_providers,
        allowed_models: base_constraints.and_then(|c| c.allowed_models.clone()),
        max_effort: EffortCap::tighter(
            governance_policy.max_effort,
            base_constraints.and_then(|c| c.max_effort),
        ),
        monthly_spend_cap_cents: tighter_cap(
            org_spend_cap,
            base_constraints.and_then(|c| c.monthly_spend_cap_cents),
        ),
        monthly_token_cap: tighter_cap(
            governance_policy.monthly_token_cap,
            base_constraints.and_then(|c| c.monthly_token_cap),
        ),
        monthly_compute_credit_cap: tighter_cap(
            governance_policy.monthly_compute_credit_cap,
            base_constraints.and_then(|c| c.monthly_compute_credit_cap),
        ),
        mcp_allowlist: intersect_allowlist(
            &governance_policy.mcp_allowlist,
            base_constraints.and_then(|c| c.mcp_allowlist.as_deref()),
        ),
        mcp_denylist: union_denylist(
            &governance_policy.mcp_denylist,
            base_constraints.map(|c| c.mcp_denylist.as_slice()).unwrap_or(&[]),
        ),
        web_domain_allowlist: intersect_allowlist(
            &governance_policy.web_domain_allowlist,
            base_constraints.and_then(|c| c.web_domain_allowlist.as_deref()),
        ),
        web_domain_denylist: union_denylist(
            &governance_policy.web_domain_denylist,
            base_constraints
                .map(|c| c.web_domain_denylist.as_slice())
                .unwrap_or(&[]),
        ),
    };

    let effective = EffectiveUserPolicy {
        role: role.clone(),
        seat_tier,
        capabilities,
        allowed_capabilities,
        effective_permissions,
        constraints,
    };

    ResolvedPolicy {
        seat_tier,
        role,
        llm_policy,
        mcp_skill_policy,
        governance_policy,
        effective,
        legacy_compat,
        synced_at_ms: now_ms,
        privilege_dropped: false,
        privilege_drop_note: String::new(),
    }
}

fn allowlist_narrowed(before: &Option<Vec<String>>, after: &Option<Vec<String>>) -> bool {
    match (before, after) {
        (None, Some(_)) => true,
        (Some(b), Some(a)) => {
            let after_set: BTreeSet<&String> = a.iter().collect();
            b.iter().any(|item| !after_set.contains(item))
        }
        _ => false,
    }
}

fn denylist_expanded(before: &[String], after: &[String]) -> bool {
    let before_set: BTreeSet<&String> = before.iter().collect();
    after.iter().any(|item| !before_set.contains(item))
}

/// Returns true if moving from `before` to `after` removed any previously allowed capability,
/// downgraded the seat tier, or narrowed any constraint.
pub fn privileges_dropped(before: &EffectiveUserPolicy, after: &EffectiveUserPolicy) -> bool {
    let after_set: BTreeSet<Capability> = after.allowed_capabilities.iter().copied().collect();
    if before.allowed_capabilities.iter().any(|c| !after_set.contains(c)) {
        return true;
    }
    if before.seat_tier == SeatTier::EnterpriseFull && after.seat_tier == SeatTier::BotOnly {
        return true;
    }
    if before
        .constraints
        .allowed_providers
        .iter()
        .any(|p| !after.constraints.allowed_providers.contains(p))
    {
        return true;
    }
    if allowlist_narrowed(&before.constraints.allowed_models, &after.constraints.allowed_models) {
        return true;
    }
    if allowlist_narrowed(&before.constraints.mcp_allowlist, &after.constraints.mcp_allowlist)
        || denylist_expanded(&before.constraints.mcp_denylist, &after.constraints.mcp_denylist)
    {
        return true;
    }
    if allowlist_narrowed(
        &before.constraints.web_domain_allowlist,
        &after.constraints.web_domain_allowlist,
    ) || denylist_expanded(
        &before.constraints.web_domain_denylist,
        &after.constraints.web_domain_denylist,
    ) {
        return true;
    }
    if let Some(after_eff) = after.constraints.max_effort {
        if before.constraints.max_effort.is_none_or(|b| after_eff < b) {
            return true;
        }
    }
    for (b, a) in [
        (before.constraints.monthly_spend_cap_cents, after.constraints.monthly_spend_cap_cents),
        (before.constraints.monthly_token_cap, after.constraints.monthly_token_cap),
        (
            before.constraints.monthly_compute_credit_cap,
            after.constraints.monthly_compute_credit_cap,
        ),
    ] {
        if let Some(a_cap) = a {
            if b.is_none_or(|b_cap| a_cap < b_cap) {
                return true;
            }
        }
    }
    false
}

// ====================================================== Policy state & denials

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyState {
    /// Not signed in to Backplane Enterprise (personal/local mode): no Enterprise restrictions.
    Unenrolled,
    /// Signed in and verified policy is active.
    Active(ResolvedPolicy),
    /// Token was revoked or expired (`401`/`403`): fail closed on all governed actions.
    Revoked { reason: String },
    /// Server or cache returned malformed/unreadable policy: fail closed.
    Invalid { reason: String },
    /// Signed in (`secrets/enterprise.json` exists) but no verified policy has synced yet: fail closed.
    Unverified { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyDenial {
    pub capability: Option<Capability>,
    pub source: ResolutionSource,
    pub seat_tier: Option<SeatTier>,
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for PolicyDenial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn model_matches(pattern: &str, model: &str) -> bool {
    let p = pattern.trim();
    let m = model.trim();
    if p == "*" {
        return true;
    }
    match p.strip_suffix('*') {
        Some(prefix) => m.starts_with(prefix),
        None => p == m,
    }
}

fn normalize_host(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    let after_scheme = s
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(&s);
    let host_port = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_no_auth = host_port.rsplit('@').next().unwrap_or(host_port);
    if let Some(after) = host_no_auth.strip_prefix('[') {
        after.split(']').next().unwrap_or("").to_string()
    } else {
        host_no_auth.split(':').next().unwrap_or("").to_string()
    }
}

fn host_matches_pattern(host: &str, pat: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    let p = pat.trim().to_ascii_lowercase();
    if h.is_empty() || p.is_empty() {
        return false;
    }
    if let Some(suffix) = p.strip_prefix("*.") {
        h == suffix
            || (h.len() > suffix.len()
                && h.ends_with(suffix)
                && h.as_bytes()[h.len() - suffix.len() - 1] == b'.')
    } else {
        h == p
            || (h.len() > p.len()
                && h.ends_with(&p)
                && h.as_bytes()[h.len() - p.len() - 1] == b'.')
    }
}

fn host_matches_list(host: &str, list: &[String]) -> bool {
    let h = normalize_host(host);
    list.iter().any(|p| host_matches_pattern(&h, p))
}

impl PolicyState {
    pub fn is_enforced(&self) -> bool {
        !matches!(self, PolicyState::Unenrolled)
    }

    pub fn resolved(&self) -> Option<&ResolvedPolicy> {
        match self {
            PolicyState::Active(p) => Some(p),
            _ => None,
        }
    }

    fn fail_closed_denial(&self, cap: Option<Capability>) -> Option<PolicyDenial> {
        match self {
            PolicyState::Unenrolled | PolicyState::Active(_) => None,
            PolicyState::Revoked { reason } => Some(PolicyDenial {
                capability: cap,
                source: ResolutionSource::PolicyUnavailable,
                seat_tier: None,
                code: "enterprise_session_revoked",
                message: format!(
                    "Blocked: your Backplane Enterprise session expired or was revoked ({reason}). Sign in again in Settings → Accounts."
                ),
            }),
            PolicyState::Invalid { reason } => Some(PolicyDenial {
                capability: cap,
                source: ResolutionSource::PolicyUnavailable,
                seat_tier: None,
                code: "enterprise_policy_invalid",
                message: format!(
                    "Blocked: Backplane Enterprise policy could not be verified ({reason}). Refresh your Enterprise connection or contact your org admin."
                ),
            }),
            PolicyState::Unverified { reason } => Some(PolicyDenial {
                capability: cap,
                source: ResolutionSource::PolicyUnavailable,
                seat_tier: None,
                code: "enterprise_policy_unverified",
                message: format!(
                    "Blocked: Backplane Enterprise policy has not been verified yet ({reason}). Refresh your Enterprise connection in Settings → Accounts."
                ),
            }),
        }
    }

    /// Check whether a single capability is allowed.
    pub fn check_capability(&self, cap: Capability) -> Result<(), PolicyDenial> {
        if let Some(d) = self.fail_closed_denial(Some(cap)) {
            return Err(d);
        }
        let PolicyState::Active(p) = self else {
            return Ok(());
        };
        // Defense-in-depth: check capability record directly.
        if let Some(eff) = p.effective.capabilities.iter().find(|c| c.id == cap) {
            if eff.allowed && !eff.org_hard_denied && !eff.seat_tier_blocked {
                return Ok(());
            }
            let code = if eff.org_hard_denied {
                "enterprise_org_hard_deny"
            } else if eff.seat_tier_blocked {
                "enterprise_seat_tier_blocked"
            } else {
                "enterprise_policy_denied"
            };
            let detail = if eff.explanation.is_empty() {
                if eff.seat_tier_blocked {
                    "Requires Enterprise Full seat tier; blocked on Persistent Bot-Only seat.".into()
                } else if eff.org_hard_denied {
                    "Denied by organization hard-deny policy.".into()
                } else {
                    "Denied by organization permission policy.".into()
                }
            } else {
                eff.explanation.clone()
            };
            return Err(PolicyDenial {
                capability: Some(cap),
                source: eff.source,
                seat_tier: Some(p.seat_tier),
                code,
                message: format!("{} is blocked: {}", cap.label(), detail),
            });
        }
        // Fail closed if capability was somehow missing from resolved table.
        Err(PolicyDenial {
            capability: Some(cap),
            source: ResolutionSource::PolicyUnavailable,
            seat_tier: Some(p.seat_tier),
            code: "enterprise_policy_denied",
            message: format!("{} is blocked by organization policy.", cap.label()),
        })
    }

    /// Check whether a reasoning effort level is permitted.
    pub fn check_effort(&self, effort: &str) -> Result<(), PolicyDenial> {
        let Some(req) = EffortCap::from_effort_str(effort) else {
            return Ok(());
        };
        if let Some(d) = self.fail_closed_denial(Some(Capability::AiModelsHighEffort)) {
            return Err(d);
        }
        let PolicyState::Active(p) = self else {
            return Ok(());
        };
        if matches!(req, EffortCap::High | EffortCap::Max) {
            if let Err(mut d) = self.check_capability(Capability::AiModelsHighEffort) {
                d.code = "enterprise_effort_capped";
                d.message = format!(
                    "Reasoning effort `{effort}` is blocked: {} ({}).",
                    Capability::AiModelsHighEffort.label(),
                    d.message
                );
                return Err(d);
            }
        }
        if let Some(cap) = p.effective.constraints.max_effort {
            if req > cap {
                return Err(PolicyDenial {
                    capability: Some(Capability::AiModelsHighEffort),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_effort_capped",
                    message: format!(
                        "Reasoning effort `{effort}` exceeds your organization's maximum effort cap (`{}`).",
                        cap.as_str()
                    ),
                });
            }
        }
        Ok(())
    }

    /// Check whether using `(agent_provider, model, base_url, effort)` is permitted.
    pub fn check_llm(
        &self,
        agent_provider: &str,
        model: &str,
        base_url: Option<&str>,
        effort: &str,
    ) -> Result<(), PolicyDenial> {
        self.check_capability(Capability::AiLlmUse)?;
        if !effort.trim().is_empty() {
            self.check_effort(effort)?;
        }
        let PolicyState::Active(p) = self else {
            return Ok(());
        };

        let self_hosted_urls: Vec<&str> = p
            .llm_policy
            .providers
            .iter()
            .filter(|r| r.provider == LlmProvider::SelfHosted)
            .filter_map(|r| r.base_url.as_deref())
            .collect();

        let mapped = LlmProvider::from_agent(agent_provider, base_url, &self_hosted_urls);
        let is_external = mapped.map_or(true, |lp| lp.is_external());

        if is_external {
            if let Err(mut d) = self.check_capability(Capability::AiModelsExternalProviders) {
                d.code = "enterprise_provider_blocked";
                d.message = format!(
                    "Provider `{agent_provider}` is blocked: external hosted LLM providers are disabled by your organization (self-hosted endpoints only)."
                );
                return Err(d);
            }
        }

        let Some(lp) = mapped else {
            // Unmapped external provider (e.g. grok/muse/pi/omp): allowed only if org does NOT
            // require ZDR and does NOT restrict allowed_providers to a subset, or if legacy_compat
            // with default open llmPolicy.
            if p.llm_policy.zdr_required {
                return Err(PolicyDenial {
                    capability: Some(Capability::AiModelsExternalProviders),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_zdr_required",
                    message: format!(
                        "Provider `{agent_provider}` is blocked: your organization requires zero-data-retention (ZDR) providers."
                    ),
                });
            }
            if !p.llm_policy.providers.is_empty() {
                return Err(PolicyDenial {
                    capability: Some(Capability::AiModelsExternalProviders),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_provider_blocked",
                    message: format!(
                        "Provider `{agent_provider}` is not on your organization's allowed LLM provider list."
                    ),
                });
            }
            return Ok(());
        };

        // If the org did not configure an explicit LLM provider allowlist and does not require ZDR,
        // allow mapped providers while still enforcing any user-level model allowlist.
        if p.llm_policy.providers.is_empty()
            && !p.llm_policy.zdr_required
            && p.effective.constraints.allowed_providers.is_empty()
        {
            let trimmed_model = model.trim();
            if !trimmed_model.is_empty() && trimmed_model != "default" {
                if let Some(ref user_models) = p.effective.constraints.allowed_models {
                    if !user_models.iter().any(|pat| model_matches(pat, trimmed_model)) {
                        return Err(PolicyDenial {
                            capability: Some(Capability::AiLlmUse),
                            source: ResolutionSource::UserOverrideDeny,
                            seat_tier: Some(p.seat_tier),
                            code: "enterprise_model_blocked",
                            message: format!(
                                "Model `{trimmed_model}` is not permitted under your effective model allowlist."
                            ),
                        });
                    }
                }
            }
            return Ok(());
        }

        // Check org LlmPolicy provider rule + ZDR + model patterns + pinned base_url.
        let Some(rule) = p.llm_policy.providers.iter().find(|r| r.provider == lp) else {
            return Err(PolicyDenial {
                capability: Some(Capability::AiLlmUse),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_provider_blocked",
                message: format!(
                    "Provider `{agent_provider}` is not allowed by your organization's LLM policy."
                ),
            });
        };
        if p.llm_policy.zdr_required && !rule.zdr {
            return Err(PolicyDenial {
                capability: Some(Capability::AiLlmUse),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_zdr_required",
                message: format!(
                    "Provider `{agent_provider}` is blocked: your organization requires zero-data-retention (ZDR) providers."
                ),
            });
        }
        if !p.effective.constraints.allowed_providers.contains(&lp) {
            return Err(PolicyDenial {
                capability: Some(Capability::AiLlmUse),
                source: ResolutionSource::UserOverrideDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_provider_blocked",
                message: format!(
                    "Provider `{agent_provider}` is not permitted under your effective Enterprise policy."
                ),
            });
        }
        if let Some(ref allowed_url) = rule.base_url {
            if let Some(got) = base_url.map(str::trim).filter(|u| !u.is_empty()) {
                if allowed_url.trim_end_matches('/') != got.trim_end_matches('/') {
                    return Err(PolicyDenial {
                        capability: Some(Capability::AiLlmUse),
                        source: ResolutionSource::OrgHardDeny,
                        seat_tier: Some(p.seat_tier),
                        code: "enterprise_endpoint_blocked",
                        message: format!(
                            "Endpoint `{got}` is blocked: your organization pins `{agent_provider}` to `{allowed_url}`."
                        ),
                    });
                }
            } else if lp == LlmProvider::SelfHosted {
                return Err(PolicyDenial {
                    capability: Some(Capability::AiLlmUse),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_endpoint_blocked",
                    message: format!(
                        "Self-hosted provider requires the organization-pinned endpoint `{allowed_url}`."
                    ),
                });
            }
        } else if lp == LlmProvider::SelfHosted {
            return Err(PolicyDenial {
                capability: Some(Capability::AiLlmUse),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_endpoint_blocked",
                message: "Self-hosted provider has no organization-pinned endpoint configured.".into(),
            });
        }

        // Check model patterns when a concrete model is chosen (empty = provider default).
        let trimmed_model = model.trim();
        if !trimmed_model.is_empty() && trimmed_model != "default" {
            if !rule.models.is_empty() && !rule.models.iter().any(|pat| model_matches(pat, trimmed_model)) {
                return Err(PolicyDenial {
                    capability: Some(Capability::AiLlmUse),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_model_blocked",
                    message: format!(
                        "Model `{trimmed_model}` is not allowed by your organization's LLM policy."
                    ),
                });
            }
            if let Some(ref user_models) = p.effective.constraints.allowed_models {
                if !user_models.iter().any(|pat| model_matches(pat, trimmed_model)) {
                    return Err(PolicyDenial {
                        capability: Some(Capability::AiLlmUse),
                        source: ResolutionSource::UserOverrideDeny,
                        seat_tier: Some(p.seat_tier),
                        code: "enterprise_model_blocked",
                        message: format!(
                            "Model `{trimmed_model}` is not permitted under your effective model allowlist."
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// Check whether using an MCP server is permitted (capability + allowlist/denylist + transport + remote host).
    pub fn check_mcp_server(
        &self,
        server_id: &str,
        transport: &str,
        url: &str,
    ) -> Result<(), PolicyDenial> {
        self.check_capability(Capability::ToolsMcpUse)?;
        let PolicyState::Active(p) = self else {
            return Ok(());
        };
        let id = server_id.trim().to_ascii_lowercase();
        if p.effective
            .constraints
            .mcp_denylist
            .iter()
            .any(|d| d.eq_ignore_ascii_case(&id))
        {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsMcpUse),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_mcp_blocked",
                message: format!("MCP server `{server_id}` is blocked by organization denylist."),
            });
        }
        if let Some(ref allow) = p.effective.constraints.mcp_allowlist {
            if !allow.iter().any(|a| a.eq_ignore_ascii_case(&id)) {
                return Err(PolicyDenial {
                    capability: Some(Capability::ToolsMcpUse),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_mcp_blocked",
                    message: format!(
                        "MCP server `{server_id}` is not on your organization's MCP allowlist."
                    ),
                });
            }
        }
        if !transport.trim().is_empty() && !p.mcp_skill_policy.transport_allowed(transport) {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsMcpUse),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_mcp_blocked",
                message: format!(
                    "MCP transport `{transport}` is disabled by organization MCP policy."
                ),
            });
        }
        if !url.trim().is_empty() {
            let host = normalize_host(url);
            if !host.is_empty() && !p.mcp_skill_policy.remote_host_allowed(&host) {
                return Err(PolicyDenial {
                    capability: Some(Capability::ToolsMcpUse),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_mcp_blocked",
                    message: format!(
                        "Remote MCP host `{host}` is not on your organization's allowed remote host list."
                    ),
                });
            }
        }
        Ok(())
    }

    /// Check whether registering/editing a personal MCP server is permitted.
    pub fn check_mcp_register(&self, transport: &str, url: &str) -> Result<(), PolicyDenial> {
        self.check_capability(Capability::ToolsMcpRegisterPersonal)?;
        let PolicyState::Active(p) = self else {
            return Ok(());
        };
        if !p.mcp_skill_policy.allow_user_mcp_servers {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsMcpRegisterPersonal),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_mcp_blocked",
                message: "Registering personal MCP servers is disabled by your organization's MCP policy.".into(),
            });
        }
        if !transport.trim().is_empty() && !p.mcp_skill_policy.transport_allowed(transport) {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsMcpRegisterPersonal),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_mcp_blocked",
                message: format!(
                    "MCP transport `{transport}` is disabled by organization MCP policy."
                ),
            });
        }
        if !url.trim().is_empty() {
            let host = normalize_host(url);
            if !host.is_empty() && !p.mcp_skill_policy.remote_host_allowed(&host) {
                return Err(PolicyDenial {
                    capability: Some(Capability::ToolsMcpRegisterPersonal),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_mcp_blocked",
                    message: format!(
                        "Remote MCP host `{host}` is not on your organization's allowed remote host list."
                    ),
                });
            }
        }
        Ok(())
    }

    /// Check whether running a skill is permitted.
    pub fn check_skill_run(&self, skill_id: &str, is_bundled: bool) -> Result<(), PolicyDenial> {
        self.check_capability(Capability::ToolsSkillsRun)?;
        let PolicyState::Active(p) = self else {
            return Ok(());
        };
        if is_bundled && p.mcp_skill_policy.bundled_skill_disabled(skill_id) {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsSkillsRun),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_skill_blocked",
                message: format!(
                    "Bundled skill `{skill_id}` is disabled by your organization's skill policy."
                ),
            });
        }
        Ok(())
    }

    /// Check whether installing/editing a custom skill is permitted.
    pub fn check_skill_install(&self, is_git: bool) -> Result<(), PolicyDenial> {
        self.check_capability(Capability::ToolsSkillsInstall)?;
        let PolicyState::Active(p) = self else {
            return Ok(());
        };
        if !p.mcp_skill_policy.allow_user_skills {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsSkillsInstall),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_skill_blocked",
                message: "Installing custom skills is disabled by your organization's skill policy.".into(),
            });
        }
        if is_git && !p.mcp_skill_policy.allow_git_skills {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsSkillsInstall),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_skill_blocked",
                message: "Installing Git-backed skills is disabled by your organization's skill policy.".into(),
            });
        }
        Ok(())
    }

    /// Check whether fetching/browsing a web URL is permitted (`tools.web.fetch` + domain rules).
    pub fn check_web_url(&self, url: &str) -> Result<(), PolicyDenial> {
        self.check_capability(Capability::ToolsWebFetch)?;
        let PolicyState::Active(p) = self else {
            return Ok(());
        };
        let host = normalize_host(url);
        if host.is_empty() || matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
            return Ok(());
        }
        if host_matches_list(&host, &p.effective.constraints.web_domain_denylist) {
            return Err(PolicyDenial {
                capability: Some(Capability::ToolsWebFetch),
                source: ResolutionSource::OrgHardDeny,
                seat_tier: Some(p.seat_tier),
                code: "enterprise_web_domain_blocked",
                message: format!("Domain `{host}` is blocked by your organization's web domain denylist."),
            });
        }
        if let Some(ref allow) = p.effective.constraints.web_domain_allowlist {
            if !host_matches_list(&host, allow) {
                return Err(PolicyDenial {
                    capability: Some(Capability::ToolsWebFetch),
                    source: ResolutionSource::OrgHardDeny,
                    seat_tier: Some(p.seat_tier),
                    code: "enterprise_web_domain_blocked",
                    message: format!("Domain `{host}` is not on your organization's web domain allowlist."),
                });
            }
        }
        Ok(())
    }

    /// Check an agent MCP tool invocation against the 44-capability policy.
    pub fn check_tool(&self, tool_name: &str, args: &Value) -> Result<(), PolicyDenial> {
        if !self.is_enforced() {
            return Ok(());
        }
        // Even tools without a capability require a valid session. Recovery
        // (sign out, refresh) is a separate RPC, never an agent tool.
        if let Some(d) = self.fail_closed_denial(None) {
            return Err(d);
        }
        let tool_name = tool_name.strip_prefix("mcp__backplane__").unwrap_or(tool_name);
        // MCP dispatch already unpacks tool_call. Provider permission prompts
        // can still present the wrapper and must check the actual operation.
        let (tool_name, args) = if tool_name == "tool_call" {
            crate::agents::discovery::call_target(args).ok_or_else(|| self.unknown_tool())?
        } else {
            (tool_name, args)
        };
        match tool_name {
            // Explicit introspection and coordination exceptions for active sessions.
            "orchestrator_capabilities"
            | "model_list"
            | "account_list"
            | "machine_list"
            | "thread_list"
            | "thread_read"
            | "thread_wait"
            | "thread_wait_now"
            | "thread_interrupt"
            | "thread_settle"
            | "thread_reply"
            | "task_status"
            | "task_cancel"
            | "lock_acquire"
            | "lock_release"
            | "lock_cancel"
            | "lock_list"
            | "work_list"
            | "work_watch"
            | "work_unwatch"
            | "work_cancel"
            | "ask_user"
            | "permission_prompt"
            | "tool_search"
            | "harness_guide"
            | "told_check" | "told_mark" | "task_board_list" | "task_board_add"
            | "task_board_update" | "task_board_remove" | "task_board_import"
            | "wake_list" | "wake_cancel" | "memory_search" | "memory_zoom"
            | "settings_inspect" => Ok(()),

            // LLM & delegation
            "wake_on" => self.check_capability(Capability::AiLlmUse),
            "thread_launch" | "delegate_task" | "thread_send" => {
                self.check_capability(Capability::AiLlmUse)?;
                let prov = args["provider"].as_str().unwrap_or("");
                let model = args["model"].as_str().unwrap_or("");
                let effort = args["effort"].as_str().unwrap_or("");
                if !effort.is_empty() {
                    self.check_effort(effort)?;
                }
                if !prov.is_empty() {
                    self.check_llm(prov, model, None, effort)?;
                }
                Ok(())
            }
            "thread_update" => {
                let prov = args["provider"].as_str().unwrap_or("");
                let model = args["model"].as_str().unwrap_or("");
                let effort = args["effort"].as_str().unwrap_or("");
                if !effort.is_empty() {
                    self.check_effort(effort)?;
                }
                if !prov.is_empty() {
                    self.check_llm(prov, model, None, effort)?;
                }
                Ok(())
            }

            // Shell & terminals
            "work_run" | "terminal_open" | "terminal_send" | "terminal_read" | "terminal_close" => {
                self.check_capability(Capability::ToolsShellExec)
            }

            // Files
            "files_write" | "files_mkdir" | "files_rename" => {
                self.check_capability(Capability::ToolsFilesWrite)
            }
            "files_delete" => self.check_capability(Capability::ToolsFilesDelete),
            "files_list" | "files_read" | "files_show" => Ok(()),
            // a link opened for the person: a web address by the web rules, the rest is Backplane's own screens
            "link_open" => match args["url"].as_str().map(str::trim).filter(|u| ["http:", "https:"].iter().any(|s| u.get(..s.len()).is_some_and(|h| h.eq_ignore_ascii_case(s)))) {
                Some(url) => {
                    self.check_web_url(url)?;
                    // The browser and the policy must agree about the destination.
                    crate::files::openlink::kind(url).map(|_| ()).map_err(|message| PolicyDenial {
                        capability: Some(Capability::ToolsWebFetch),
                        source: ResolutionSource::OrgHardDeny,
                        seat_tier: self.resolved().map(|p| p.seat_tier),
                        code: "enterprise_web_domain_blocked",
                        message: message.into(),
                    })
                }
                None => Ok(()),
            },
            "file_share" => self.check_capability(Capability::CollabFilesShareExternal),

            // Browser / Preview
            "preview_open" | "preview_navigate" => {
                self.check_capability(Capability::MachinesRemoteBrowser)?;
                if let Some(url) = args["url"].as_str().filter(|u| !u.trim().is_empty()) {
                    self.check_web_url(url)?;
                }
                Ok(())
            }
            "preview_snapshot" | "preview_click" | "preview_type" | "preview_press"
            | "preview_scroll" | "preview_evaluate" | "preview_wait_for" | "preview_resize"
            | "preview_status" | "task_list" | "task_get" | "task_save" | "task_delete" | "task_run"
            | "task_step" | "task_pause" | "task_end" => {
                self.check_capability(Capability::MachinesRemoteBrowser)
            }

            // Secrets
            "secret_list" => self.check_capability(Capability::SecretsRead),
            "secret_run" => self.check_capability(Capability::SecretsInject),
            "secret_request" => self.check_capability(Capability::SecretsManage),

            // MCP management
            "kicad_code" => {
                self.check_capability(Capability::ToolsMcpUse)?;
                self.check_capability(Capability::BoardsWrite)
            }
            "code_run" | "mcp_list" | "mcp_test" => self.check_capability(Capability::ToolsMcpUse),
            "mcp_add" | "mcp_update" | "mcp_remove" | "mcp_import" => {
                let transport = args["transport"].as_str().unwrap_or("");
                let url = args["url"].as_str().unwrap_or("");
                self.check_mcp_register(transport, url)
            }

            // Skills management
            "skill_list" => self.check_capability(Capability::ToolsSkillsRun),
            "skill_add" | "skill_update" | "skill_remove" => {
                let is_git = args["git"].as_str().is_some_and(|s| !s.trim().is_empty())
                    || args["source"].as_str() == Some("git");
                self.check_skill_install(is_git)
            }

            // Hardware / KiCad / Altium / SolidCraft / Plan
            "viewer_show" | "viewer_render" | "mech_tab" | "kicad_ipc_status" | "altium_status"
            | "review_comments" | "plan_get" | "fab_profile" | "gerber_verify" => {
                self.check_capability(Capability::BoardsRead)
            }
            "design_review" | "design_review_judged" => {
                self.check_capability(Capability::BoardsRead)?;
                self.check_capability(Capability::AiLlmUse)
            }
            "tscircuit_export" => {
                self.check_capability(Capability::BoardsRead)?;
                self.check_capability(Capability::ToolsShellExec)
            }
            "review_comment" => self.check_capability(Capability::BoardsComment),
            "kicad_edit"
            | "kicad_ipc"
            | "kicad_select"
            | "kicad_bring_back"
            | "kicad_sim"
            | "bloodroute"
            | "kicad_export10"
            | "altium_write"
            | "plan_propose"
            | "plan_update"
            | "plan_approve"
            | "plan_route"
            | "plan_stop"
            | "plan_verify" => self.check_capability(Capability::BoardsWrite),
            "altium_script" => {
                self.check_capability(Capability::BoardsWrite)?;
                self.check_capability(Capability::ToolsShellExec)
            }
            "blender_library" | "blender_status" | "blender_inspect" => self.check_capability(Capability::BoardsRead),
            "blender_exec" | "blender_runtime" | "blender_open" => self.check_capability(Capability::ToolsShellExec),
            "blender_material" | "blender_render" | "blender_import" | "blender_stage"
            | "blender_swatches" => self.check_capability(Capability::BoardsWrite),
            "sexcrandr_status" => self.check_capability(Capability::BoardsRead),
            "sexcrandr_render" => self.check_capability(Capability::BoardsWrite),
            "sexcrandr_open" => self.check_capability(Capability::ToolsShellExec),
            "solidcraft_inspect_design" | "solidcraft_measure" | "solidcraft_body_topology"
            | "solidcraft_pending" | "solidcraft_skill_reference" | "solidcraft_look"
            | "solidcraft_summary" | "solidcraft_status" | "solidcraft_find_commands"
            | "solidcraft_version" | "solidcraft_list_commands" | "solidcraft_describe_command"
            | "solidcraft_running" | "solidcraft_check_parameters" => {
                self.check_capability(Capability::BoardsRead)
            }
            "solidcraft_call" | "solidcraft_checkpoint" | "solidcraft_batch"
            | "solidcraft_call_command" | "solidcraft_cancel" | "solidcraft_compare_picture"
            | "solidcraft_execute" | "solidcraft_export" | "solidcraft_new_design"
            | "solidcraft_open" | "solidcraft_redo" | "solidcraft_save" | "solidcraft_screenshot"
            | "solidcraft_set_parameter" | "solidcraft_undo" | "solidcraft_run_script" => {
                self.check_capability(Capability::BoardsWrite)
            }

            // Orders
            "order_status" | "order_review" => self.check_capability(Capability::OrdersRead),
            "order_quote" | "order_ask" | "order_cancel" => self.check_capability(Capability::OrdersWrite),

            // Swarms & Rooms
            "swarm_create" | "swarm_control" | "room_post" | "room_read" | "room_create"
            | "room_list" | "room_keep" | "room_join" | "room_leave" => {
                self.check_capability(Capability::CollabRoomsUse)
            }
            "bot_create" | "routine_set" | "routine_delete" | "charter_set" => {
                self.check_capability(Capability::ComputeBotsManage)
            }
            "bot_whoami" | "bot_list" | "bot_send" | "memory_save" | "memory_recall"
            | "memory_forget" | "memory_list" | "space_set" | "space_get" | "space_page"
            | "routine_list" | "project_list" | "project_create" | "project_state_set"
            | "voice_dictionary_add" | "plane_read" | "notify_person" | "remind_person"
            | "tell_person" | "decide" | "escalate"
            | "person_timezone" | "focus_calendar_block" | "focus_publish_brief"
            | "focus_set_pillar" | "focus_snapshot" | "focus_stage_decision"
            | "focus_track_commitment" => self.check_capability(Capability::ComputeBotsOperate),
            // the person's own phone widgets: words and numbers the agent already has
            "widget_set" | "widget_list" | "widget_delete" => Ok(()),
            "mail" | "mail_context" | "mail_dispose" | "mail_done" | "mail_list" | "mail_read"
            | "mail_search" | "mail_snooze" | "mail_tag" | "gmail_search" | "gmail_read"
            | "gmail_send" | "gmail_draft" | "calendar_events" | "calendar_create"
            | "calendar_update" | "calendar_delete" | "google_accounts" => {
                self.check_capability(Capability::MailManage)
            }

            // Settings
            "settings_propose" => Ok(()),

            // External MCP tool calls (e.g. mcp__<server>__<tool>)
            n if n.starts_with("mcp__") => {
                let (server, tool) = n[5..].split_once("__").ok_or_else(|| self.unknown_tool())?;
                if server.is_empty() || tool.is_empty() || server.eq_ignore_ascii_case("backplane") {
                    return Err(self.unknown_tool());
                }
                if server == "pcbparts" {
                    self.check_capability(Capability::PartsRead)
                } else {
                    self.check_mcp_server(server, "", "")
                }
            }

            _ => Err(self.unknown_tool()),
        }
    }

    fn unknown_tool(&self) -> PolicyDenial {
        PolicyDenial {
            capability: None,
            source: ResolutionSource::PolicyUnavailable,
            seat_tier: self.resolved().map(|p| p.seat_tier),
            code: "enterprise_unknown_tool",
            message: "Blocked: no Enterprise policy rule for this tool.".into(),
        }
    }

    /// Check an agent `permission_prompt` tool request before asking the user.
    pub fn check_permission_prompt(&self, tool_name: &str, input: &Value) -> Result<(), PolicyDenial> {
        if !self.is_enforced() {
            return Ok(());
        }
        if let Some(d) = self.fail_closed_denial(None) {
            return Err(d);
        }
        let lower = tool_name.trim().to_ascii_lowercase();
        match lower.as_str() {
            "read" | "glob" | "grep" | "ls" | "notebookread" | "todowrite" | "toolsearch" => Ok(()),
            "bash" | "shell" | "run_command" | "exec" | "terminal" => {
                self.check_capability(Capability::ToolsShellExec)?;
                let cmd = input["command"]
                    .as_str()
                    .or_else(|| input["CommandLine"].as_str())
                    .or_else(|| input["cmd"].as_str())
                    .unwrap_or("");
                self.check_shell_git_subcommands(cmd)?;
                Ok(())
            }
            "write" | "edit" | "multiedit" | "notebookedit" | "write_file" | "edit_file"
            | "apply_patch" => self.check_capability(Capability::ToolsFilesWrite),
            "delete" | "delete_file" | "remove_file" => {
                self.check_capability(Capability::ToolsFilesDelete)
            }
            "websearch" | "web_search" | "search_web" => {
                self.check_capability(Capability::ToolsWebSearch)
            }
            "webfetch" | "web_fetch" | "fetch_url" | "read_url_content" => {
                let url = input["url"]
                    .as_str()
                    .or_else(|| input["Url"].as_str())
                    .unwrap_or("");
                self.check_web_url(url)
            }
            n if n.starts_with("mcp__") => self.check_tool(tool_name, input),
            _ => self.check_tool(tool_name, input),
        }
    }

    /// Inspect shell commands in `permission_prompt` for governed git operations
    /// (`git push`, `git push --force`/`-f`, `git merge`, `gh pr create`).
    fn check_shell_git_subcommands(&self, cmd: &str) -> Result<(), PolicyDenial> {
        let lower = cmd.to_ascii_lowercase();
        let tokens: Vec<&str> = lower.split_whitespace().collect();
        for w in tokens.windows(2) {
            if w[0] == "git" && w[1] == "push" {
                self.check_capability(Capability::GitPush)?;
                if tokens.iter().any(|t| {
                    matches!(*t, "--force" | "-f" | "--force-with-lease" | "--force-if-includes")
                        || t.starts_with("--force-with-lease=")
                }) {
                    self.check_capability(Capability::GitForcePush)?;
                }
            }
            if w[0] == "git" && matches!(w[1], "merge" | "rebase") {
                self.check_capability(Capability::GitBranchMerge)?;
            }
        }
        if tokens.windows(3).any(|w| w == ["gh", "pr", "create"]) {
            self.check_capability(Capability::GitPrCreate)?;
        }
        Ok(())
    }

    /// Check a hub RPC method + params against Enterprise policy.
    /// Authentication, status, sign-out, and passive UI reads remain available so a user
    /// with a revoked token or restricted seat can always inspect status, refresh, or sign out.
    pub fn check_rpc(&self, method: &str, params: &Value) -> Result<(), PolicyDenial> {
        if !self.is_enforced() {
            return Ok(());
        }
        // Saving a project goal is a board write, just like fab.intent.
        if method == "project.home" && params["op"].as_str() == Some("intent") {
            return self.check_capability(Capability::BoardsWrite);
        }
        // The same method carries both sign-in and privileged operations.
        // Keep recovery reachable even if the current credentials are revoked.
        if method == "enterprise" {
            let op = params["op"].as_str().unwrap_or("status");
            let capability = match op {
                "status" | "policy" | "refresh" | "begin" | "finish" | "set_token"
                | "cancel" | "sign_out" | "sync_now" | "autolink_unlink" | "autolink_reconnect" => return Ok(()),
                // The member overview can include partial results. Its individual
                // admin sections are filtered by the server.
                "teams.me" | "teams.overview" | "teams.summary" | "teams.billing_status" => {
                    return self.fail_closed_denial(None).map_or(Ok(()), Err);
                }
                "teams.org" | "teams.members" | "teams.list" | "teams.invitations"
                | "teams.invite" | "teams.revoke_invitation" | "teams.set_role"
                | "teams.set_status" | "teams.set_seat_tier" | "teams.remove_member" => Capability::AdminManage,
                "teams.billing" => Capability::BillingManage,
                "home.get" | "home.request" | "home.start" => Capability::ComputeVmUse,
                "home.requests" => Capability::ComputeVmManage,
                "libraries.get" | "libraries.sync" | "libraries.add_to_kicad" => Capability::PartsRead,
                "libraries.use_model" => {
                    self.check_capability(Capability::PartsRead)?;
                    Capability::ToolsFilesWrite
                }
                "orders.list" | "orders.get" | "orders.events" | "orders.documents"
                | "orders.download_document" | "orders.bom" => Capability::OrdersRead,
                "orders.transition" if params["state"].as_str().map(str::trim) == Some("ordered") => {
                    Capability::OrdersApprove
                }
                "orders.create" | "orders.transition" | "orders.issue" => Capability::OrdersWrite,
                _ => return Err(PolicyDenial {
                    capability: None,
                    source: ResolutionSource::PolicyUnavailable,
                    seat_tier: self.resolved().map(|p| p.seat_tier),
                    code: "enterprise_unknown_operation",
                    message: "This Enterprise action is unavailable in this version.".into(),
                }),
            };
            return self.check_capability(capability);
        }
        // Always permit Enterprise lifecycle, views, and passive session management.
        if method.starts_with("view.")
            || matches!(
                method,
                "enterprise.view"
                    | "enterprise.act"
                    | "subscribe"
                    | "unsubscribe"
                    | "shell.sync"
                    | "thread.open"
                    | "thread.entries"
                    | "threads.list"
                    | "projects.list"
                    | "chats.list"
                    | "history.list"
                    | "badge.list"
                    | "privacy.ids"
                    | "limits.get"
                    | "models.list"
                    | "thread.picker"
                    | "thread.usage"
                    | "thread.queue"
                    | "thread.work"
                    | "thread.context"
                    | "sandbox.page"
                    | "sandbox.thread"
                    | "bots.list"
                    | "presence.get"
                    | "bot.tasks.get"
                    | "approval.cards.get"
                    | "approval.grants.get"
                    | "bot.memory.conflicts"
                    | "prompt.second_machine.get"
                    | "locks.list"
                    | "mentions.list"
                    | "mentions.resolve"
                    | "accounts.page"
                    | "accounts.usage"
                    | "account.view"
                    | "accounts"
                    | "devices.page"
                    | "machines.page"
                    | "mcp.page"
                    | "skill.page"
                    | "browser.page"
                    | "notify.page"
                    | "ring.page"
                    | "voice.page"
                    | "voice.view"
                    | "onboard.view"
                    | "search"
                    | "find"
                    | "turn.interrupt"
                    | "thread.settle"
                    | "thread.unsettle"
                    | "thread.pin"
                    | "thread.unpin"
                    | "thread.archive"
                    | "thread.unarchive"
                    | "thread.rename"
                    | "thread.snooze"
                    | "thread.reorder"
                    | "thread.back"
                    | "sidebar.act"
                    | "push.ack"
                    | "push.ack_all"
                    | "push.state"
                    | "push.mute"
                    | "glance.get"
                    | "widgets.list"
                    | "widgets.get"
                    | "widgets.save"
                    | "widgets.delete"
                    | "widgets.act"
                    | "push.status"
                    | "push.test"
                    | "push.seen"
                    | "push.clear"
                    | "push.mark_all_read"
                    | "desk.look"
                    | "tray.quit"
                    | "star.offer"
                    | "star.nudge"
                    | "telemetry.notice"
                    | "telemetry.notice.act"
                    | "update.status"
                    | "update.check"
                    | "fleet.update.status"
                    | "solidcraft.web.status"
                    | "fab.look"
                    | "project.card"
                    | "project.home"
                    | "attachment.get"
                    | "message.image"
                    | "link.resolve"
                    | "room.posts"
                    | "swarm.get"
                    | "swarm.list"
                    | "improvements.projects"
                    | "improvements.project"
                    | "clone.status"
                    | "clone.dest"
                    | "agents.fresh"
            )
        {
            return Ok(());
        }

        match method {
            "blender.runtime" => self.check_capability(Capability::ToolsShellExec),
            // AI turns, prompts, provider/model/effort selection
            "turn.start" | "thread.btw" | "message.send" | "text.write" => {
                self.check_capability(Capability::AiLlmUse)
            }
            "thread.effort" => {
                let eff = params["effort"].as_str().unwrap_or("");
                self.check_effort(eff)
            }
            "thread.provider" => {
                let prov = params["provider"].as_str().unwrap_or("");
                let model = params["model"].as_str().unwrap_or("");
                let eff = params["effort"].as_str().unwrap_or("");
                if !prov.is_empty() {
                    self.check_llm(prov, model, None, eff)
                } else if !eff.is_empty() {
                    self.check_effort(eff)
                } else {
                    Ok(())
                }
            }
            "thread.model" => {
                let prov = params["provider"].as_str().unwrap_or("");
                let model = params["model"].as_str().unwrap_or("");
                let eff = params["effort"].as_str().unwrap_or("");
                if !prov.is_empty() {
                    self.check_llm(prov, model, None, eff)
                } else {
                    Ok(())
                }
            }
            "thread.modes" => {
                let model = params["model"].as_str().unwrap_or("");
                let eff = params["effort"].as_str().unwrap_or("");
                if !eff.is_empty() {
                    self.check_effort(eff)?;
                }
                if !model.is_empty() {
                    if let PolicyState::Active(p) = self {
                        if let Some(ref allow) = p.effective.constraints.allowed_models {
                            if !allow.iter().any(|pat| model_matches(pat, model)) {
                                return Err(PolicyDenial {
                                    capability: Some(Capability::AiLlmUse),
                                    source: ResolutionSource::UserOverrideDeny,
                                    seat_tier: Some(p.seat_tier),
                                    code: "enterprise_model_blocked",
                                    message: format!(
                                        "Model `{model}` is not permitted under your effective model allowlist."
                                    ),
                                });
                            }
                        }
                    } else if let Some(d) = self.fail_closed_denial(Some(Capability::AiLlmUse)) {
                        return Err(d);
                    }
                }
                Ok(())
            }
            "thread.create" => {
                self.check_capability(Capability::AiLlmUse)?;
                let prov = params["provider"].as_str().unwrap_or("");
                let model = params["model"].as_str().unwrap_or("");
                let eff = params["effort"].as_str().unwrap_or("");
                if !eff.is_empty() {
                    self.check_effort(eff)?;
                }
                if !prov.is_empty() {
                    self.check_llm(prov, model, None, eff)?;
                }
                Ok(())
            }
            "thread.pick" => match params["action"].as_str().unwrap_or("") {
                "effort" => self.check_effort(params["value"].as_str().unwrap_or("")),
                "provider" => self.check_llm(params["value"].as_str().unwrap_or(""), "", None, ""),
                "model" => {
                    let model = params["value"].as_str().unwrap_or("");
                    if !model.is_empty() {
                        if let Some(d) = self.fail_closed_denial(Some(Capability::AiLlmUse)) {
                            return Err(d);
                        }
                        if let PolicyState::Active(p) = self {
                            if let Some(ref allow) = p.effective.constraints.allowed_models {
                                if !allow.iter().any(|pat| model_matches(pat, model)) {
                                    return Err(PolicyDenial {
                                        capability: Some(Capability::AiLlmUse),
                                        source: ResolutionSource::UserOverrideDeny,
                                        seat_tier: Some(p.seat_tier),
                                        code: "enterprise_model_blocked",
                                        message: format!(
                                            "Model `{model}` is not permitted under your effective model allowlist."
                                        ),
                                    });
                                }
                            }
                        }
                    }
                    Ok(())
                }
                _ => Ok(()),
            },

            // Terminals & shell execution
            "machine.term.new" | "machine.term.signin" | "machine.term.write" | "term.open" | "term.new" | "term.input" | "term.write" | "term.restart" => {
                self.check_capability(Capability::ToolsShellExec)
            }

            // File operations
            "fs.mkdir" => self.check_capability(Capability::ToolsFilesWrite),
            "files.op" => {
                let op = params["op"].as_str().unwrap_or("");
                match op {
                    "delete" | "rm" | "remove" => {
                        self.check_capability(Capability::ToolsFilesDelete)
                    }
                    "write" | "mkdir" | "rename" | "move" | "create" | "save" => {
                        self.check_capability(Capability::ToolsFilesWrite)
                    }
                    _ => self.check_capability(Capability::ToolsFilesWrite),
                }
            }

            // Git & Code Governance
            "git.status" | "git.diff" | "git.review" | "viewer.review" | "history.refs" | "viewer.diff" | "viewer.refs"
            | "viewer.compare" | "clone.start" | "clone.repos" | "clone.retry" => {
                self.check_capability(Capability::GitRepoRead)
            }
            "git.revert" | "git.hunk" | "viewer.hunk" => self.check_capability(Capability::ToolsFilesWrite),
            "review.code" => { self.check_capability(Capability::GitRepoRead)?; if matches!(params["op"].as_str(), Some("send")) || params["send"] == true { self.check_capability(Capability::AiLlmUse) } else { Ok(()) } }
            "git.act" | "viewer.git" => match params["action"].as_str().unwrap_or("commit") {
                "commit_push" | "push" => self.check_capability(Capability::GitPush),
                "commit_push_pr" | "pr" => {
                    self.check_capability(Capability::GitPush)?;
                    self.check_capability(Capability::GitPrCreate)
                }
                "force_push" => {
                    self.check_capability(Capability::GitPush)?;
                    self.check_capability(Capability::GitForcePush)
                }
                "merge" => self.check_capability(Capability::GitBranchMerge),
                _ => self.check_capability(Capability::ToolsFilesWrite),
            },

            // Machines & remote browser
            "machines.setup.page" | "machines.setup.act" | "machines.page.act" | "devices.page.act" | "hub.offer.take" | "hub.offer.done" => {
                self.check_capability(Capability::MachinesPair)
            }
            "browser" | "bots.browser" | "browser.page.act" => {
                self.check_capability(Capability::MachinesRemoteBrowser)?;
                if let Some(url) = params["url"].as_str().filter(|u| !u.trim().is_empty()) {
                    self.check_web_url(url)?;
                }
                Ok(())
            }

            // MCP & Skills pages
            "mcp.page.act" => match params["action"].as_str().unwrap_or("") {
                "mcp-add" | "mcp-gallery" | "mcp-import" | "mcp-save" | "mcp-dup" => {
                    self.check_mcp_register(
                        params["fields"]["mtrans"].as_str().unwrap_or(""),
                        params["fields"]["murl"].as_str().unwrap_or(""),
                    )
                }
                "mcp-toggle" | "mcp-test" | "mcp-scope" | "mcp-tool" | "mcp-allow"
                | "mcp-remove" | "mcp-code-run" => self.check_capability(Capability::ToolsMcpUse),
                "mcp-pcbparts" => self.check_capability(Capability::PartsRead),
                _ => Ok(()),
            },
            "skill.page.act" => match params["action"].as_str().unwrap_or("") {
                "skill-add" | "skill-save" => {
                    let is_git = params["ui"]["mode"].as_str() == Some("git")
                        || params["fields"]["skgit"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty());
                    self.check_skill_install(is_git)
                }
                "skill-toggle" | "skill-bundled-toggle" | "skill-scope" | "skill-remove"
                | "skill-allow" => self.check_capability(Capability::ToolsSkillsRun),
                _ => Ok(()),
            },

            // Bots, rooms, swarms, grants
            "bot.say" | "bots.say" | "bot.tasks.act" | "bots.give" | "presence.act" => {
                self.check_capability(Capability::ComputeBotsOperate)
            }
            "bots.create" | "bot.create" | "bots.delete" | "bot.delete" | "bots.routine" | "home.move" => {
                self.check_capability(Capability::ComputeBotsManage)
            }
            "approval.cards.act" | "approval.grants.revoke" | "prompt.second_machine.act" => {
                self.check_capability(Capability::ComputeBotsGrant)
            }
            "room.post" | "room.post.delete" | "room.keep" | "room.delete" | "bots.post"
            | "bots.room" | "swarm.create" | "swarm.post" | "swarm.act" => {
                self.check_capability(Capability::CollabRoomsUse)
            }

            // Secrets
            "secret.list" | "secret.asks" => self.check_capability(Capability::SecretsRead),
            "secret.set" | "secret.del" | "secret.dismiss" => {
                self.check_capability(Capability::SecretsManage)
            }

            // Hardware: parts, boards, orders
            "kicad.blood.review_focus" if params["clear"] == true => self.check_capability(Capability::BoardsWrite),
            "mgmt.bom.alts" | "mgmt.life.part" => self.check_capability(Capability::PartsRead),
            "mgmt.bom.edit" => self.check_capability(Capability::PartsWrite),
            "review.release" => self.check_capability(Capability::PartsRelease),
            "viewer.files" | "viewer.eda" | "viewer.watch" | "viewer.layers" | "viewer.probe" | "viewer.resync" | "viewer.box_select" | "viewer.mech_select" | "viewer.refine" | "viewer.info"
            | "viewer.rail" | "kicad.watch" | "kicad.probe" | "kicad.resync" | "kicad.box_select" | "kicad.mech_select" | "kicad.info" | "boards.list"
            | "kicad.blood.scene" | "kicad.blood.review_focus" | "kicad.components" | "review.page" | "review.bom" | "review.checks"
            | "review.released" | "review.list" | "kicad.checks.list" | "kicad.checks.watch"
            | "plan.get" | "fab.profile" => self.check_capability(Capability::BoardsRead),
            "viewer.redline" | "kicad.redline" => {
                self.check_capability(Capability::BoardsRead)?;
                self.check_capability(Capability::BoardsComment)?;
                self.check_capability(Capability::AiLlmUse)
            }
            "review.comment" | "review.tick" => self.check_capability(Capability::BoardsComment),
            "kicad.shell" | "kicad.blood.edit" | "kicad.blood.takeover" | "kicad.checks.run" | "kicad.checks.fix" | "kicad.export10" | "plan.approve"
            | "plan.enable" | "plan.update" | "plan.seed" | "plan.stop" | "plan.resume" | "plan.verify"
            | "fab.intent" | "kicad.optimize" | "viewer.optimize" => self.check_capability(Capability::BoardsWrite),
            "thread.order" => self.check_capability(Capability::OrdersRead),
            // Buy it prepares a quote. Placing the order is a separate transition.
            "order.buy" | "order.cancel" | "thread.buy" => {
                self.check_capability(Capability::OrdersWrite).map_err(|mut denial| {
                    if denial.code == "enterprise_policy_denied" {
                        denial.message = if method == "order.cancel" {
                            "You need permission to edit orders to cancel this quote.".into()
                        } else {
                            "You need permission to draft orders to request a quote.".into()
                        };
                    }
                    denial
                })?;
                // Only order.buy starts an agent. Refuse before creating a thread
                // when the person can approve orders but cannot run an agent.
                if method == "order.buy" {
                    self.check_capability(Capability::AiLlmUse).map_err(|mut denial| {
                        denial.message = "Buy it uses an agent to prepare a quote. Ask your team admin for AI access or ask a teammate to request the quote.".into();
                        denial
                    })?;
                }
                Ok(())
            }

            // Admin / updates
            "app.update" | "update.now" | "update.cancel" | "update.later" | "update.channel" | "fleet.update.start" | "fleet.update.cancel" | "fleet.update.settings" => {
                self.check_capability(Capability::AdminManage)
            }

            _ => Ok(()),
        }
    }

    /// Sanitized JSON summary for clients (GPUI, Web, Mobile) — NEVER contains bearer tokens or secrets.
    pub fn summary_json(&self) -> Value {
        match self {
            PolicyState::Unenrolled => json!({
                "enforced": false,
                "status": "unenrolled",
            }),
            PolicyState::Revoked { reason } => json!({
                "enforced": true,
                "status": "revoked",
                "error": reason,
                "allowedCapabilities": [],
                "deniedCapabilities": [],
                "hardDeniedCapabilities": [],
                "privilegeDropped": true,
            }),
            PolicyState::Invalid { reason } => json!({
                "enforced": true,
                "status": "invalid",
                "error": reason,
                "allowedCapabilities": [],
                "deniedCapabilities": [],
                "hardDeniedCapabilities": [],
                "privilegeDropped": false,
            }),
            PolicyState::Unverified { reason } => json!({
                "enforced": true,
                "status": "unverified",
                "error": reason,
                "allowedCapabilities": [],
                "deniedCapabilities": [],
                "hardDeniedCapabilities": [],
                "privilegeDropped": false,
            }),
            PolicyState::Active(p) => {
                let denied: Vec<Value> = p
                    .effective
                    .capabilities
                    .iter()
                    .filter(|c| !c.allowed)
                    .map(|c| {
                        json!({
                            "id": c.id.id(),
                            "label": c.id.label(),
                            "source": c.source.as_str(),
                            "orgHardDenied": c.org_hard_denied,
                            "seatTierBlocked": c.seat_tier_blocked,
                            "explanation": c.explanation,
                        })
                    })
                    .collect();
                let allowed: Vec<&'static str> =
                    p.effective.allowed_capabilities.iter().map(|c| c.id()).collect();
                let hard_denied: Vec<&'static str> = p
                    .governance_policy
                    .hard_denied_capabilities
                    .iter()
                    .map(|c| c.id())
                    .collect();
                let allowed_providers: Vec<&'static str> = p
                    .effective
                    .constraints
                    .allowed_providers
                    .iter()
                    .map(|pr| pr.as_str())
                    .collect();
                json!({
                    "enforced": true,
                    "status": "active",
                    "seatTier": p.seat_tier.as_str(),
                    "seatTierLabel": p.seat_tier.label(),
                    "seatTierDescription": p.seat_tier.description(),
                    "role": p.role,
                    "legacyCompat": p.legacy_compat,
                    "zdrRequired": p.llm_policy.zdr_required,
                    "syncedAtMs": p.synced_at_ms,
                    "privilegeDropped": p.privilege_dropped,
                    "privilegeDropNote": p.privilege_drop_note,
                    "allowedCapabilities": allowed,
                    "deniedCapabilities": denied,
                    "hardDeniedCapabilities": hard_denied,
                    "constraints": {
                        "allowedProviders": allowed_providers,
                        "allowedModels": p.effective.constraints.allowed_models,
                        "maxEffort": p.effective.constraints.max_effort.map(|e| e.as_str()),
                        "monthlySpendCapCents": p.effective.constraints.monthly_spend_cap_cents,
                        "monthlyTokenCap": p.effective.constraints.monthly_token_cap,
                        "monthlyComputeCreditCap": p.effective.constraints.monthly_compute_credit_cap,
                        "mcpAllowlist": p.effective.constraints.mcp_allowlist,
                        "mcpDenylist": p.effective.constraints.mcp_denylist,
                        "webDomainAllowlist": p.effective.constraints.web_domain_allowlist,
                        "webDomainDenylist": p.effective.constraints.web_domain_denylist,
                    },
                })
            }
        }
    }

    /// Parse a compact `ResolvedPolicy` or fail-closed status stored in `State.settings[SETTING_KEY]`.
    pub fn from_setting(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return PolicyState::Unenrolled;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            return PolicyState::Invalid {
                reason: "stored enterprise policy setting is malformed".into(),
            };
        };
        match v["status"].as_str().unwrap_or("") {
            "unenrolled" | "" if v["enforced"] == false => PolicyState::Unenrolled,
            "revoked" => PolicyState::Revoked {
                reason: v["error"].as_str().unwrap_or("session revoked").into(),
            },
            "invalid" => PolicyState::Invalid {
                reason: v["error"].as_str().unwrap_or("invalid policy").into(),
            },
            "unverified" => PolicyState::Unverified {
                reason: v["error"].as_str().unwrap_or("policy unverified").into(),
            },
            "active" => {
                if let Some(res) = v.get("resolved") {
                    match serde_json::from_value::<ResolvedPolicy>(res.clone()) {
                        Ok(p) => PolicyState::Active(p),
                        Err(e) => PolicyState::Invalid {
                            reason: format!("stored enterprise policy is unreadable: {e}"),
                        },
                    }
                } else {
                    PolicyState::Invalid {
                        reason: "stored enterprise policy missing resolved payload".into(),
                    }
                }
            }
            _ => PolicyState::Invalid {
                reason: "unknown enterprise policy status".into(),
            },
        }
    }

    /// Encode this state for storage in `State.settings[SETTING_KEY]`.
    pub fn to_setting(&self) -> String {
        match self {
            PolicyState::Unenrolled => String::new(),
            PolicyState::Active(p) => json!({
                "enforced": true,
                "status": "active",
                "resolved": p,
            })
            .to_string(),
            PolicyState::Revoked { reason } => json!({
                "enforced": true,
                "status": "revoked",
                "error": reason,
            })
            .to_string(),
            PolicyState::Invalid { reason } => json!({
                "enforced": true,
                "status": "invalid",
                "error": reason,
            })
            .to_string(),
            PolicyState::Unverified { reason } => json!({
                "enforced": true,
                "status": "unverified",
                "error": reason,
            })
            .to_string(),
        }
    }
}


/// Cached variant of `from_state`: avoids re-parsing `enterprise.policy` JSON on every `present.keys` call.
pub fn from_state_cached(st: &crate::state::State) -> Arc<PolicyState> {
    static UNENROLLED: OnceLock<Arc<PolicyState>> = OnceLock::new();
    let Some(raw) = st.settings.get(SETTING_KEY).filter(|r| !r.is_empty()) else {
        return Arc::clone(UNENROLLED.get_or_init(|| Arc::new(PolicyState::Unenrolled)));
    };
    static LAST: Mutex<Option<(String, Arc<PolicyState>)>> = Mutex::new(None);
    {
        let g = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, v)) = g.as_ref() {
            if k == raw {
                return Arc::clone(v);
            }
        }
    }
    let parsed = Arc::new(PolicyState::from_setting(raw));
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((raw.clone(), Arc::clone(&parsed)));
    parsed
}

// ====================================================== Per-home PolicyStore

fn store() -> &'static RwLock<HashMap<PathBuf, PolicyState>> {
    static STORE: OnceLock<RwLock<HashMap<PathBuf, PolicyState>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn initial_sync_gates() -> &'static Mutex<HashMap<PathBuf, Arc<tokio::sync::watch::Sender<bool>>>> {
    static GATES: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::watch::Sender<bool>>>>> =
        OnceLock::new();
    GATES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Synchronously warm the in-memory policy store from `<home>/enterprise-policy.json` if present.
/// Call before `agents::Agents::start` so recovering turns see a valid disk cache immediately.
pub fn preload(home: &Path) -> PolicyState {
    state_for(home)
}

/// Mark that the hub's initial boot `/v1/policy` sync is in flight for `home`.
/// Callers invoking `wait_for_initial_sync` while `state_for` is `Unverified` will wait
/// briefly for this sync to settle rather than failing closed mid-boot.
pub(crate) fn begin_initial_sync(home: &Path) {
    let key = home_key(home);
    let mut g = initial_sync_gates().lock().unwrap();
    let (tx, _) = tokio::sync::watch::channel(false);
    g.insert(key, Arc::new(tx));
}

/// Signal that the hub's initial boot `/v1/policy` sync has settled (succeeded, legacy,
/// revoked, invalid, or failed) so any waiting turns/RPCs proceed immediately.
pub(crate) fn finish_initial_sync(home: &Path) {
    let key = home_key(home);
    let tx = initial_sync_gates().lock().unwrap().get(&key).cloned();
    if let Some(tx) = tx {
        let _ = tx.send(true);
    }
}

/// Return the current `PolicyState` for `home`, waiting up to `timeout` ONLY if the hub is
/// enrolled with no disk-cached policy yet (`PolicyState::Unverified`) AND the initial boot
/// `/v1/policy` sync is currently in flight.
pub async fn wait_for_initial_sync(home: &Path, timeout: Duration) -> PolicyState {
    let st = state_for(home);
    if !matches!(st, PolicyState::Unverified { .. }) {
        return st;
    }
    let rx = {
        let key = home_key(home);
        let g = initial_sync_gates().lock().unwrap();
        g.get(&key).map(|tx| tx.subscribe())
    };
    let Some(mut rx) = rx else {
        return st;
    };
    if *rx.borrow() {
        return state_for(home);
    }
    let _ = tokio::time::timeout(timeout, rx.wait_for(|done| *done)).await;
    state_for(home)
}

fn home_key(home: &Path) -> PathBuf {
    crate::plat::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf())
}

fn cache_path(home: &Path) -> PathBuf {
    home.join(CACHE_FILE)
}

// Serialize cache replacement and removal, never holding the policy reader lock over disk.
static PENDING_CACHE: Mutex<BTreeMap<PathBuf, ResolvedPolicy>> = Mutex::new(BTreeMap::new());

pub(super) fn retry_cache(home: &Path) {
    let mut pending = PENDING_CACHE.lock().unwrap();
    if pending.is_empty() { return }
    let key = home_key(home);
    if let Some(policy) = pending.get(&key) {
        if write_cache(home, policy).is_ok() { pending.remove(&key); }
    }
}

fn write_cache(home: &Path, policy: &ResolvedPolicy) -> std::io::Result<()> {
    if crate::copy::on() { return Ok(()) }
    let body = serde_json::to_string_pretty(policy).map_err(std::io::Error::other)?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(home)?;
    let tmp = home.join(format!(
        ".enterprise-policy-{}-{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(body.as_bytes())?;
            f.write_all(b"\n")?;
            f.sync_all()
        })
        .and_then(|_| std::fs::rename(&tmp, cache_path(home)));
    if result.is_err() { let _ = std::fs::remove_file(&tmp); }
    result
}

fn remove_cache(home: &Path) {
    if crate::copy::on() {
        return;
    }
    let _ = std::fs::remove_file(cache_path(home));
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyTransition {
    pub privileges_dropped: bool,
    pub seat_downgraded: bool,
    pub vm_use_revoked: bool,
}

/// Install a newly synced `ResolvedPolicy` for `home`, detecting privilege drops and
/// updating the on-disk sanitized cache.
pub fn set_active(home: &Path, mut policy: ResolvedPolicy) -> PolicyTransition {
    let key = home_key(home);
    let mut pending = PENDING_CACHE.lock().unwrap();
    let mut g = store().write().unwrap();
    let prev = g.get(&key).and_then(|s| s.resolved());
    let dropped = prev.is_some_and(|b| privileges_dropped(&b.effective, &policy.effective));
    let seat_downgraded = prev.is_some_and(|b| {
        b.seat_tier == SeatTier::EnterpriseFull && policy.seat_tier == SeatTier::BotOnly
    });
    let vm_use_revoked = prev.is_some_and(|b| {
        b.effective.allowed_capabilities.contains(&Capability::ComputeVmUse)
            && !policy
                .effective
                .allowed_capabilities
                .contains(&Capability::ComputeVmUse)
    });
    if dropped {
        policy.privilege_dropped = true;
        policy.privilege_drop_note = if seat_downgraded {
            "Your seat tier changed to Persistent Bot-Only; full-seat capabilities are now restricted."
                .into()
        } else {
            "Your organization permissions were tightened; restricted capabilities take effect immediately."
                .into()
        };
    }
    let policy_for_cache = policy.clone();
    g.insert(key.clone(), PolicyState::Active(policy));
    drop(g);
    if let Err(e) = write_cache(home, &policy_for_cache) {
        eprintln!("Enterprise policy is active but could not be saved ({e}). Will retry at the next sync.");
        pending.insert(key, policy_for_cache);
    } else {
        pending.remove(&key);
    }
    finish_initial_sync(home);
    PolicyTransition {
        privileges_dropped: dropped,
        seat_downgraded,
        vm_use_revoked,
    }
}

/// Immediately fail closed on token revocation/expiry (`401`/`403`), purging any cached policy.
pub fn set_revoked(home: &Path, reason: impl Into<String>) {
    invalidate(home, PolicyState::Revoked { reason: reason.into() });
}

/// Immediately fail closed on malformed/corrupted policy payload.
pub fn set_invalid(home: &Path, reason: impl Into<String>) {
    invalidate(home, PolicyState::Invalid { reason: reason.into() });
}

// An offline restart must not restore grants superseded by a bad response.
// Cancel delayed writes too, or a later retry can recreate the old cache.
fn invalidate(home: &Path, state: PolicyState) {
    let key = home_key(home);
    let mut pending = PENDING_CACHE.lock().unwrap();
    pending.remove(&key);
    store().write().unwrap().insert(key, state);
    remove_cache(home);
    finish_initial_sync(home);
}

/// Mark an enrolled home as unverified until policy sync completes (fail-closed).
pub fn set_unverified(home: &Path, reason: impl Into<String>) {
    let key = home_key(home);
    let mut g = store().write().unwrap();
    if !matches!(g.get(&key), Some(PolicyState::Active(_) | PolicyState::Revoked { .. })) {
        g.insert(key, PolicyState::Unverified { reason: reason.into() });
    }
    drop(g);
    finish_initial_sync(home);
}

/// Clear Enterprise policy state on sign-out (returns to `Unenrolled`).
pub fn clear(home: &Path) {
    let key = home_key(home);
    let mut pending = PENDING_CACHE.lock().unwrap();
    pending.remove(&key);
    remove_cache(home);
    store().write().unwrap().remove(&key);
    finish_initial_sync(home);
    initial_sync_gates().lock().unwrap().remove(&key);
}

/// Read the authoritative `PolicyState` for a hub `home`.
///
/// - If `<home>/secrets/enterprise.json` does not exist -> `Unenrolled` (personal/local mode).
/// - If in-memory store has a state for `home` -> returns it.
/// - Otherwise loads `<home>/enterprise-policy.json` if present (fail-closed `Invalid` if corrupted),
///   or returns `Unverified` (fail-closed) when enrolled with no cached policy yet.
pub fn state_for(home: &Path) -> PolicyState {
    if !super::has_secrets_cached(home) {
        return PolicyState::Unenrolled;
    }
    let key = home_key(home);
    if let Some(st) = store().read().unwrap().get(&key).cloned() {
        return st;
    }
    // Serialize cold reads with replacement and removal. Another sync may
    // have installed a more restrictive policy while we waited.
    let _cache_guard = PENDING_CACHE.lock().unwrap();
    if let Some(st) = store().read().unwrap().get(&key).cloned() {
        return st;
    }
    // Load persisted cache if present.
    let cp = cache_path(home);
    match std::fs::read_to_string(&cp) {
        Ok(text) => match serde_json::from_str::<ResolvedPolicy>(&text) {
            Ok(p) => {
                eprintln!("Using cached Enterprise policy from {} ms since the epoch. It may be older than the last policy applied, including any tighter restrictions, until sync succeeds.", p.synced_at_ms);
                let st = PolicyState::Active(p);
                store().write().unwrap().insert(key, st.clone());
                st
            }
            Err(e) => {
                let st = PolicyState::Invalid {
                    reason: format!("cached enterprise policy is corrupted: {e}"),
                };
                store().write().unwrap().insert(key, st.clone());
                st
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PolicyState::Unverified {
            reason: "waiting for initial organization policy sync".into(),
        },
        Err(e) => PolicyState::Invalid {
            reason: format!("could not read cached enterprise policy: {e}"),
        },
    }
}

/// For tests: `home` is signed in to a company whose policy allows everything but `deny`.
#[cfg(test)]
pub(crate) fn set_for_test(home: &Path, deny: &[Capability]) {
    if !super::has_secrets_cached(home) { super::write_secrets(home, &serde_json::from_value(serde_json::json!({"url":"https://example.com","token":"t"})).unwrap()).unwrap(); }
    let mut p = resolve_policy(None, None, 1000);
    for c in &mut p.effective.capabilities { c.allowed = !deny.contains(&c.id); c.org_hard_denied = false; c.seat_tier_blocked = false; }
    set_active(home, p);
}

/// Convenience wrappers against `state_for(home)`.
pub fn check_capability(home: &Path, cap: Capability) -> Result<(), PolicyDenial> {
    state_for(home).check_capability(cap)
}


#[cfg(test)]
pub fn check_llm(
    home: &Path,
    provider: &str,
    model: &str,
    base_url: Option<&str>,
    effort: &str,
) -> Result<(), PolicyDenial> {
    state_for(home).check_llm(provider, model, base_url, effort)
}


pub fn check_mcp_register(home: &Path, transport: &str, url: &str) -> Result<(), PolicyDenial> {
    state_for(home).check_mcp_register(transport, url)
}


pub fn check_skill_install(home: &Path, is_git: bool) -> Result<(), PolicyDenial> {
    state_for(home).check_skill_install(is_git)
}


pub fn check_rpc(home: &Path, method: &str, params: &Value) -> Result<(), PolicyDenial> {
    state_for(home).check_rpc(method, params)
}

pub fn check_tool(home: &Path, tool_name: &str, args: &Value) -> Result<(), PolicyDenial> {
    state_for(home).check_tool(tool_name, args)
}

pub fn check_permission_prompt(
    home: &Path,
    tool_name: &str,
    input: &Value,
) -> Result<(), PolicyDenial> {
    state_for(home).check_permission_prompt(tool_name, input)
}

/// Apply `PolicyState` restrictions to a desktop/phone picker payload (`present/keys.rs`):
/// marks blocked providers, models, and effort levels `ok: false` with their refusal note.
pub fn apply_to_picker(mut picker: Value, state: &PolicyState, provider: &str) -> Value {
    if !state.is_enforced() {
        return picker;
    }
    if let Some(providers) = picker.get_mut("providers").and_then(Value::as_array_mut) {
        for p in providers {
            let pid = p["label"]
                .as_str()
                .unwrap_or("")
                .trim_start_matches('@')
                .to_string();
            if p["ok"].as_bool().unwrap_or(true) {
                if let Err(denial) = state.check_llm(&pid, "", None, "") {
                    p["ok"] = json!(false);
                    p["note"] = json!(denial.message);
                }
            }
        }
    }
    if let Some(models) = picker.get_mut("models").and_then(Value::as_array_mut) {
        for m in models {
            let mid = m["value"].as_str().unwrap_or("").to_string();
            if m["ok"].as_bool().unwrap_or(true) {
                if let Err(denial) = state.check_llm(provider, &mid, None, "") {
                    m["ok"] = json!(false);
                    m["note"] = json!(denial.message);
                }
            }
        }
    }
    if let Some(efforts) = picker.get_mut("efforts").and_then(Value::as_array_mut) {
        for e in efforts {
            let val = e["value"].as_str().unwrap_or("").to_string();
            if e["ok"].as_bool().unwrap_or(true) {
                if let Err(denial) = state.check_effort(&val) {
                    e["ok"] = json!(false);
                    e["note"] = json!(denial.message);
                }
            }
        }
    }
    picker
}

fn strip_setting_synced_at(raw: &str) -> Option<Value> {
    let mut v: Value = serde_json::from_str(raw.trim()).ok()?;
    if let Some(res) = v.get_mut("resolved").and_then(Value::as_object_mut) {
        res.remove("syncedAtMs");
    }
    Some(v)
}

/// True when two encoded `enterprise.policy` settings are semantically identical,
/// ignoring the periodic refresh timestamp (`resolved.syncedAtMs`).
pub fn setting_unchanged(prev: &str, encoded: &str) -> bool {
    if prev == encoded {
        return true;
    }
    if prev.trim().is_empty() || encoded.trim().is_empty() {
        return false;
    }
    match (strip_setting_synced_at(prev), strip_setting_synced_at(encoded)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Publish the current policy state into `hub.info` and (when `!copy::on()`) into the hub's
/// lean state setting `enterprise.policy` so `present/` views stay in sync with zero IO.
pub async fn publish_to_hub(hub: &std::sync::Arc<crate::hub::Hub>) {
    let st = state_for(&hub.cfg.home);
    let summary = st.summary_json().to_string();
    hub.set_info(INFO_KEY, &summary).await;
    if !crate::copy::on() {
        let encoded = st.to_setting();
        let prev = hub.setting_lean(SETTING_KEY).await.unwrap_or_default();
        if !setting_unchanged(&prev, &encoded) {
            let at = crate::hub::now_ms() / 1000;
            let _ = hub
                .commit(&json!({"$": "SettingSet", "key": SETTING_KEY, "value": encoded, "at": at}))
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_policy_json() -> Value {
        json!({
            "llmPolicy": {
                "providers": [
                    { "provider": "anthropic", "models": ["claude-sonnet-*", "claude-opus-*"], "zdr": true },
                    { "provider": "openai", "models": ["*"], "zdr": false },
                    { "provider": "self_hosted", "models": ["*"], "zdr": true, "baseUrl": "https://llm.corp.internal" }
                ],
                "zdrRequired": true,
                "allowExternalMcp": false,
                "monthlyBudgetCents": 50000
            },
            "mcpSkillPolicy": {
                "allowUserMcpServers": true,
                "requireApprovalForUserMcp": true,
                "allowedTransports": ["http", "sse"],
                "allowedRemoteHosts": ["mcp.corp.internal", "*.approved.example"],
                "allowUserSkills": true,
                "allowGitSkills": false,
                "requireApprovalForScriptSkills": true,
                "disabledBundledSkills": ["sendcutsend"]
            },
            "seatTier": "enterprise_full",
            "governancePolicy": {
                "hardDeniedCapabilities": ["tools.shell.exec", "collab.files.share_external"],
                "maxEffort": "medium",
                "monthlySpendCapCents": 25000,
                "mcpAllowlist": ["kicad", "github"],
                "mcpDenylist": ["shell-remote"],
                "webDomainAllowlist": ["docs.rs", "github.com"],
                "webDomainDenylist": ["pastebin.com"]
            },
            "effectivePolicy": {
                "role": "engineer",
                "seatTier": "enterprise_full",
                "capabilities": [
                    {
                        "id": "tools.shell.exec",
                        "allowed": true,
                        "source": "user_override_allow",
                        "state": "allow",
                        "roleDefault": true,
                        "userOverride": "allow",
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Server mistakenly allowed"
                    },
                    {
                        "id": "ai.llm.use",
                        "allowed": true,
                        "source": "role_default",
                        "state": "inherit",
                        "roleDefault": true,
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Inherited as allowed from engineer role default."
                    },
                    {
                        "id": "ai.models.high_effort",
                        "allowed": true,
                        "source": "role_default",
                        "state": "inherit",
                        "roleDefault": true,
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Inherited as allowed."
                    },
                    {
                        "id": "ai.models.external_providers",
                        "allowed": true,
                        "source": "role_default",
                        "state": "inherit",
                        "roleDefault": true,
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Inherited as allowed."
                    },
                    {
                        "id": "tools.mcp.use",
                        "allowed": true,
                        "source": "role_default",
                        "state": "inherit",
                        "roleDefault": true,
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Allowed."
                    },
                    {
                        "id": "tools.skills.run",
                        "allowed": true,
                        "source": "role_default",
                        "state": "inherit",
                        "roleDefault": true,
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Allowed."
                    },
                    {
                        "id": "tools.skills.install",
                        "allowed": true,
                        "source": "role_default",
                        "state": "inherit",
                        "roleDefault": true,
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Allowed."
                    },
                    {
                        "id": "tools.web.fetch",
                        "allowed": true,
                        "source": "role_default",
                        "state": "inherit",
                        "roleDefault": true,
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Allowed."
                    },
                    {
                        "id": "git.push",
                        "allowed": false,
                        "source": "user_override_deny",
                        "state": "deny",
                        "roleDefault": true,
                        "userOverride": "deny",
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Explicitly denied for this user."
                    }
                ],
                "allowedCapabilities": [
                    "tools.shell.exec",
                    "ai.llm.use",
                    "ai.models.high_effort",
                    "ai.models.external_providers",
                    "tools.mcp.use",
                    "tools.skills.run",
                    "tools.skills.install",
                    "tools.web.fetch"
                ],
                "effectivePermissions": ["llm:use"],
                "constraints": {
                    "allowedProviders": ["anthropic", "openai", "self_hosted"],
                    "allowedModels": ["claude-sonnet-*"],
                    "maxEffort": "high",
                    "monthlySpendCapCents": 40000,
                    "mcpAllowlist": ["github", "unapproved"],
                    "mcpDenylist": ["linear"],
                    "webDomainAllowlist": ["github.com", "evil.test"],
                    "webDomainDenylist": ["reddit.com"]
                }
            }
        })
    }

    #[test]
    fn defense_in_depth_enforces_hard_deny_zdr_effort_and_constraints() {
        let resp = parse_policy_response(&sample_policy_json().to_string()).unwrap();
        let resolved = resolve_policy(None, Some(&resp), 1000);
        let st = PolicyState::Active(resolved.clone());

        // Org hard-deny beats server/user allow override!
        let shell_err = st.check_capability(Capability::ToolsShellExec).unwrap_err();
        assert_eq!(shell_err.source, ResolutionSource::OrgHardDeny);
        assert_eq!(shell_err.code, "enterprise_org_hard_deny");

        // Per-user deny works.
        let push_err = st.check_capability(Capability::GitPush).unwrap_err();
        assert_eq!(push_err.source, ResolutionSource::UserOverrideDeny);

        // Tighter org effort cap (medium) beats user high cap.
        assert!(st.check_effort("low").is_ok());
        assert!(st.check_effort("medium").is_ok());
        assert_eq!(st.check_effort("high").unwrap_err().code, "enterprise_effort_capped");
        assert_eq!(st.check_effort("max").unwrap_err().code, "enterprise_effort_capped");

        // ZDR drops non-ZDR OpenAI even though effectivePolicy listed it.
        assert!(st.check_llm("claude", "claude-sonnet-4", None, "medium").is_ok());
        assert_eq!(
            st.check_llm("claude", "claude-opus-4", None, "medium").unwrap_err().code,
            "enterprise_model_blocked"
        );
        assert_eq!(
            st.check_llm("codex", "gpt-5", None, "low").unwrap_err().code,
            "enterprise_zdr_required"
        );

        // MCP allowlist intersection + denylist union + transport + host.
        assert!(st
            .check_mcp_server("github", "http", "https://mcp.corp.internal/mcp")
            .is_ok());
        assert!(st
            .check_mcp_server("unapproved", "http", "https://mcp.corp.internal/mcp")
            .is_err());
        assert!(st
            .check_mcp_server("github", "stdio", "")
            .is_err());
        assert!(st
            .check_mcp_server("github", "http", "https://evil.example/mcp")
            .is_err());

        // Skills policy: bundled disabled + git skills disabled.
        assert!(st.check_skill_run("sendcutsend", true).is_err());
        assert!(st.check_skill_run("kicad-pcb", true).is_ok());
        assert!(st.check_skill_install(true).is_err());
        assert!(st.check_skill_install(false).is_ok());

        // Web domain allowlist intersection + denylist union.
        assert!(st.check_web_url("https://github.com/BackplaneWorks/Backplane").is_ok());
        assert!(st.check_web_url("https://docs.rs/serde").is_err()); // narrowed by user allowlist
        assert!(st.check_web_url("https://pastebin.com/raw/1").is_err());
        assert!(st.check_web_url("https://reddit.com/r/rust").is_err());

        let link = |url: &str| st.check_tool("link_open", &json!({"url":url}));
        assert!(link("https://github.com/org/repo").is_ok());
        assert!(link("backplane://thread/t1700000000-1").is_ok());
        assert!(link("HTTPS://pastebin.com/raw/1").is_err());
        assert!(link("https://github.com:invalid/").is_err());

        // Summary has zero boat branding.
        let summary = st.summary_json().to_string().to_ascii_lowercase();
        assert!(!summary.contains("boat"));
    }

    #[test]
    fn bot_only_seat_tier_blocks_all_full_seat_capabilities_even_with_allow_override() {
        let payload = json!({
            "seatTier": "bot_only",
            "effectivePolicy": {
                "role": "org_admin",
                "seatTier": "bot_only",
                "capabilities": [
                    {
                        "id": "tools.shell.exec",
                        "allowed": true,
                        "source": "user_override_allow",
                        "state": "allow",
                        "roleDefault": true,
                        "userOverride": "allow",
                        "orgHardDenied": false,
                        "seatTierBlocked": false,
                        "explanation": "Attempted override"
                    }
                ],
                "allowedCapabilities": ["tools.shell.exec", "ai.llm.use", "compute.bots.operate", "compute.vm.use", "collab.rooms.use", "parts.read", "boards.read"],
                "constraints": { "allowedProviders": ["anthropic"] }
            }
        });
        let resp = parse_policy_response(&payload.to_string()).unwrap();
        let resolved = resolve_policy(None, Some(&resp), 1000);
        let st = PolicyState::Active(resolved);

        for cap in Capability::ALL {
            if cap.bot_only_allowed() {
                assert!(st.check_capability(cap).is_ok(), "bot_only should allow {cap:?}");
            } else {
                let err = st.check_capability(cap).unwrap_err();
                assert_eq!(err.source, ResolutionSource::SeatTier, "cap {cap:?}");
                assert_eq!(err.code, "enterprise_seat_tier_blocked", "cap {cap:?}");
            }
        }
    }

    #[test]
    fn capability_snapshots_must_agree_before_granting_access() {
        let resp = parse_policy_response(&sample_policy_json().to_string()).unwrap();
        let me = parse_me_hints(&json!({
            "effectiveCapabilities": ["ai.llm.use", "parts.write"]
        })).unwrap();
        let st = PolicyState::Active(resolve_policy(Some(&me), Some(&resp), 1000));
        assert!(st.check_capability(Capability::AiLlmUse).is_ok());
        assert!(st.check_capability(Capability::PartsWrite).is_err());
        let denied = st.check_capability(Capability::AiModelsHighEffort).unwrap_err();
        assert_eq!(denied.source, ResolutionSource::PolicyUnavailable);
        let empty = parse_me_hints(&json!({"effectiveCapabilities": []})).unwrap();
        let restricted = resolve_policy(Some(&empty), Some(&resp), 2000);
        assert!(restricted.effective.allowed_capabilities.is_empty());
    }

    #[test]
    fn invalid_policy_survives_offline_restart_without_restoring_grants() {
        let dir = crate::plat::tmp::dir("pol-invalid");
        set_for_test(&dir, &[]);
        let file = cache_path(&dir);
        assert!(file.exists());
        set_invalid(&dir, "malformed policy");
        assert!(!file.exists());
        store().write().unwrap().remove(&home_key(&dir));
        assert!(matches!(state_for(&dir), PolicyState::Unverified { .. }));
        assert!(check_capability(&dir, Capability::AiLlmUse).is_err());

        std::fs::create_dir(&file).unwrap();
        set_active(&dir, resolve_policy(None, None, 1000));
        std::fs::remove_dir(&file).unwrap();
        set_invalid(&dir, "malformed policy");
        retry_cache(&dir);
        assert!(!file.exists());
        set_active(&dir, resolve_policy(None, None, 2000));
        assert!(check_capability(&dir, Capability::AiLlmUse).is_ok());
        clear(&dir);
    }

    #[test]
    fn quote_preparation_is_separate_from_approval() {
        let for_role = |role: &str| {
            let me = parse_me_hints(&json!({"role": role, "seatTier": "enterprise_full"})).unwrap();
            PolicyState::Active(resolve_policy(Some(&me), None, 1000))
        };
        let engineer = for_role("engineer");
        let purchasing = for_role("purchasing");
        let reviewer = for_role("external_reviewer");
        for method in ["order.buy", "thread.buy", "order.cancel"] {
            assert!(engineer.check_rpc(method, &json!({})).is_ok());
            let denied = reviewer.check_rpc(method, &json!({})).unwrap_err();
            assert_eq!(denied.capability, Some(Capability::OrdersWrite));
        }
        let place = json!({"op": "orders.transition", "state": "ordered"});
        assert_eq!(engineer.check_rpc("enterprise", &place).unwrap_err().capability, Some(Capability::OrdersApprove));
        assert!(purchasing.check_rpc("enterprise", &place).is_ok());
        assert!(purchasing.check_rpc("thread.buy", &json!({})).is_ok());
        assert!(purchasing.check_rpc("order.cancel", &json!({})).is_ok());
        let denied = purchasing.check_rpc("order.buy", &json!({})).unwrap_err();
        assert_eq!(denied.capability, Some(Capability::AiLlmUse));
        assert!(denied.message.contains("AI access"));
    }

    #[test]
    fn enterprise_actions_require_their_own_permissions() {
        let me = parse_me_hints(&json!({
            "role": "engineer",
            "effectiveCapabilities": ["orders.write", "parts.read"]
        })).unwrap();
        let st = PolicyState::Active(resolve_policy(Some(&me), None, 1000));
        let check = |op: &str| st.check_rpc("enterprise", &json!({"op": op}));
        assert!(check("teams.overview").is_ok());
        assert!(check("libraries.get").is_ok());
        assert!(check("orders.create").is_ok());
        assert!(check("orders.unknown").is_err());
        for (op, cap) in [
            ("teams.set_seat_tier", Capability::AdminManage),
            ("home.start", Capability::ComputeVmUse),
            ("orders.documents", Capability::OrdersRead),
            ("libraries.use_model", Capability::ToolsFilesWrite),
        ] {
            assert_eq!(check(op).unwrap_err().capability, Some(cap));
        }
        let transition = |state: &str| st.check_rpc("enterprise", &json!({
            "op": "orders.transition", "state": state
        }));
        assert!(transition("pending_approval").is_ok());
        assert_eq!(transition(" ordered ").unwrap_err().capability, Some(Capability::OrdersApprove));
    }

    #[test]
    fn malformed_policy_and_revoked_session_fail_closed() {
        assert!(parse_policy_response("not json").is_err());
        assert!(parse_policy_response(r#"{"seatTier":"bogus"}"#).is_err());
        assert!(parse_policy_response(r#"{"governancePolicy":{"hardDeniedCapabilities":["admin.manage"]}}"#).is_err());
        assert!(parse_policy_response(r#"{"governancePolicy":{"unknownKey":1}}"#).is_err());
        assert!(parse_me_hints(&json!({"seatTier": "bogus"})).is_err());

        for state in [
            PolicyState::Revoked { reason: "HTTP 401".into() },
            PolicyState::Invalid { reason: "corrupt json".into() },
            PolicyState::Unverified { reason: "offline".into() },
        ] {
            assert!(state.check_capability(Capability::AiLlmUse).is_err());
            assert!(state.check_capability(Capability::ToolsShellExec).is_err());
            assert!(state.check_rpc("turn.start", &json!({})).is_err());
            assert!(state.check_rpc("viewer.redline", &json!({})).is_err());
            assert!(state.check_rpc("kicad.redline", &json!({})).is_err());
            for name in ["terminal_open", "files_read", "settings_propose", "thread_update",
                         "permission_prompt", "order_cancel", "not_registered", "mcp__demo__read"] {
                let denial = state.check_tool(name, &json!({})).unwrap_err();
                assert_eq!(denial.code, state.fail_closed_denial(None).unwrap().code, "{name}");
            }
            assert!(state.check_permission_prompt("Read", &json!({})).is_err());
            // Auth/lifecycle RPCs still allowed so user can sign out or re-sign-in.
            for op in ["teams.invite", "home.start", "libraries.use_model", "orders.create"] {
                assert!(state.check_rpc("enterprise", &json!({"op": op})).is_err());
            }
            assert!(state.check_rpc("enterprise", &json!({"op": "sign_out"})).is_ok());
            assert!(state.check_rpc("enterprise.act", &json!({"action": "enterprise-logout"})).is_ok());
        }
    }

    fn tool_policy(allow: bool) -> PolicyState {
        let resp = parse_policy_response(&sample_policy_json().to_string()).unwrap();
        let mut policy = resolve_policy(None, Some(&resp), 1000);
        for cap in &mut policy.effective.capabilities {
            cap.allowed = allow;
            cap.org_hard_denied = false;
            cap.seat_tier_blocked = false;
        }
        PolicyState::Active(policy)
    }

    #[test]
    fn every_registered_backplane_tool_has_enterprise_policy() {
        let active = tool_policy(true);
        let revoked = PolicyState::Revoked { reason: "expired".into() };
        let names = crate::agents::mcp::registry::builtin_names();
        let mut missing = Vec::new();
        for name in &names {
            let args = if name == "tool_call" {
                json!({"name":"thread_list","arguments":{}})
            } else {
                json!({})
            };
            let qualified = format!("mcp__backplane__{name}");
            let verdict = active.check_tool(name, &args);
            assert_eq!(active.check_tool(&qualified, &args), verdict, "{name}");
            assert_eq!(active.check_permission_prompt(&qualified, &args), verdict, "{name}");
            if let Err(d) = verdict {
                missing.push(format!("{name} ({})", d.code));
            }
            for n in [name, &qualified] {
                assert_eq!(revoked.check_tool(n, &args).unwrap_err(),
                           revoked.fail_closed_denial(None).unwrap(), "{n}");
            }
        }
        assert!(missing.is_empty(), "unclassified or blocked with all capabilities: {missing:?}");
    }

    #[test]
    fn token_scopes_narrow_and_never_widen() {
        let me = parse_me_hints(&json!({
            "role": "org_admin",
            "seatTier": "enterprise_full",
            "scopes": ["parts:read", "boards:read"]
        }))
        .unwrap();
        let resolved = resolve_policy(Some(&me), None, 1000);
        let st = PolicyState::Active(resolved);
        assert!(st.check_capability(Capability::PartsRead).is_ok());
        assert!(st.check_capability(Capability::BoardsRead).is_ok());
        let err = st.check_capability(Capability::PartsWrite).unwrap_err();
        assert_eq!(err.source, ResolutionSource::TokenScope);
        let admin_err = st.check_capability(Capability::AdminManage).unwrap_err();
        assert_eq!(admin_err.source, ResolutionSource::TokenScope);
    }

    #[test]
    fn permission_prompt_blocks_git_force_push_and_web_domain_denylist() {
        let resp = parse_policy_response(&sample_policy_json().to_string()).unwrap();
        let mut resolved = resolve_policy(None, Some(&resp), 1000);
        // Allow shell exec for this test so we specifically test git subcommands.
        for c in &mut resolved.effective.capabilities {
            if c.id == Capability::ToolsShellExec {
                c.allowed = true;
                c.org_hard_denied = false;
            }
        }
        let st = PolicyState::Active(resolved);
        assert!(st
            .check_permission_prompt("Bash", &json!({"command": "git push origin main"}))
            .is_err());
        assert!(st
            .check_permission_prompt("WebFetch", &json!({"url": "https://pastebin.com/raw/abc"}))
            .is_err());
        assert!(st
            .check_permission_prompt("WebFetch", &json!({"url": "https://github.com/org/repo"}))
            .is_ok());
    }

    #[test]
    fn failed_policy_save_retries_offline_and_never_restores_a_cleared_policy() {
        let dir = crate::plat::tmp::dir("pol-retry");
        let file = cache_path(&dir);
        let old = dir.join("old");
        set_active(&dir, resolve_policy(None, None, 1000));
        std::fs::rename(&file, &old).unwrap();
        std::fs::create_dir(&file).unwrap();
        let mut tighter = resolve_policy(None, None, 2000);
        tighter.effective.allowed_capabilities.clear();
        set_active(&dir, tighter);
        let current = store().read().unwrap().get(&home_key(&dir)).cloned().unwrap();
        assert!(current.resolved().unwrap().effective.allowed_capabilities.is_empty());
        retry_cache(&dir);
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(old, &file).unwrap();
        retry_cache(&dir);
        let disk: ResolvedPolicy = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(disk.synced_at_ms, 2000);
        assert!(disk.effective.allowed_capabilities.is_empty());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        set_active(&dir, resolve_policy(None, None, 3000));
        clear(&dir);
        std::fs::remove_dir(&file).unwrap();
        retry_cache(&dir);
        assert!(!file.exists());
    }

    #[tokio::test]
    async fn boot_race_waits_for_initial_sync_and_respects_disk_cache_and_failures() {
        let _dir_guard = crate::plat::tmp::dir("pol-boot-race");
        let dir = _dir_guard.to_path_buf();
        let sec = super::super::Secrets {
            url: "https://enterprise.example.com".into(),
            token: "bpe_u_boot_race_tok".into(),
            org_slug: "acme".into(),
            email: "dev@example.com".into(),
            org_name: "Acme".into(),
            display_name: "Dev".into(),
            expires_at: String::new(),
        };
        super::super::write_secrets(&dir, &sec).unwrap();

        // 1) Enrolled with no disk cache yet + initial sync in flight:
        //    state_for() is Unverified, wait_for_initial_sync() waits until sync settles!
        clear(&dir);
        assert!(matches!(state_for(&dir), PolicyState::Unverified { .. }));
        begin_initial_sync(&dir);
        let dir_bg = dir.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            let resolved = resolve_policy(None, None, 1000);
            set_active(&dir_bg, resolved);
        });
        let settled = wait_for_initial_sync(&dir, Duration::from_secs(3)).await;
        assert!(matches!(settled, PolicyState::Active(_)));
        assert!(settled.check_llm("claude", "", None, "medium").is_ok());

        // 2) Simulated restart with disk cache intact:
        //    remove in-memory entry, preload() loads disk cache synchronously with zero wait!
        store().write().unwrap().remove(&home_key(&dir));
        let pre = preload(&dir);
        assert!(matches!(pre, PolicyState::Active(_)));
        let immediate = wait_for_initial_sync(&dir, Duration::from_millis(1)).await;
        assert!(matches!(immediate, PolicyState::Active(_)));

        // 3) Initial sync fails (token revoked / 401): still fails closed once settled!
        clear(&dir);
        begin_initial_sync(&dir);
        let dir_rev = dir.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            set_revoked(&dir_rev, "token revoked");
        });
        let revoked = wait_for_initial_sync(&dir, Duration::from_secs(3)).await;
        assert!(matches!(revoked, PolicyState::Revoked { .. }));
        assert_eq!(
            revoked.check_llm("claude", "", None, "").unwrap_err().code,
            "enterprise_session_revoked"
        );

        // 4) Initial sync fails with transient network error (remains Unverified after settling):
        //    still fails closed immediately without hanging!
        clear(&dir);
        begin_initial_sync(&dir);
        let dir_err = dir.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            set_unverified(&dir_err, "offline");
        });
        let unv = wait_for_initial_sync(&dir, Duration::from_secs(3)).await;
        assert!(matches!(unv, PolicyState::Unverified { .. }));
        assert_eq!(
            unv.check_llm("claude", "", None, "").unwrap_err().code,
            "enterprise_policy_unverified"
        );

        clear(&dir);
    }

}
