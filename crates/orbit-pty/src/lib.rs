pub mod integration;
pub mod osc133;
pub mod powershell;
pub mod session;

pub use integration::{
    default_integration_dir, default_shell, detect_shell_kind, prepare_shell_launch,
    prepare_shell_launch_with_zdotdir, remote_integration_command, resolve_default_shell_from,
    resolve_windows_default_shell, ShellKind, ShellLaunchPlan, BASH_INTEGRATION_SCRIPT,
    FISH_INTEGRATION_SCRIPT, PWSH_INTEGRATION_SCRIPT, ZSH_INTEGRATION_SCRIPT,
};
pub use osc133::{
    parse_osc7_cwd, unescape_osc_value, Osc133Event, Osc133LocatedEvent, Osc133Parser,
    ProgressState,
};
pub use powershell::{
    discovered_powershells, preferred_pwsh, PowerShellCandidate, PowerShellEdition,
    PowerShellSource,
};
pub use session::{
    direct_program, npm_shim_launch, resolve_agent_launch, resolve_shell_program, LocalPtySession,
    PtyError, PtyEvent, PtyWaker, PtyWriter, ShellConfig,
};
