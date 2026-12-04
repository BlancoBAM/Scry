use gtk4::gdk;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use relm4::prelude::*;
use std::cell::Cell;
use std::process::Command;
use std::thread;

mod core;
mod daemon;
mod web;

use crate::core::{
    generate_secure_password, generate_secure_pin, sanitize_session_name, AccessScope, AppConfig,
    AuthMode, CredentialsStore, DaemonClient, DaemonRequest, DaemonResponse, DependencyStatus,
    DesktopIntegration, NetworkManager, PersistenceMode, QrGenerator, SecurityMode, SessionKind,
    SessionManager, SessionStatus, SessionSummary, SystemdManager, TailscaleInfo,
    TailscaleManager,
};

struct AppModel {
    config: AppConfig,
    is_running: bool,
    is_creating: bool,
    progress_fraction: f64,
    status_log: Vec<String>,
    error_banner: Option<String>,
    generated_secret_banner: Option<String>,
    has_saved_password: bool,
    tailscale_info: TailscaleInfo,
    deps: DependencyStatus,
    current_url: String,
    lan_ip: Option<String>,
    mdns_host: String,
    password_input: String,
    new_session_name: String,
    sessions: Vec<SessionSummary>,
    sessions_dirty: Cell<bool>,
}

#[derive(Debug)]
enum AppMsg {
    StartSharing,
    ProgressUpdate(f64, String),
    SharingFinished(bool, Option<String>, String),
    StopSharing,
    StoppedFinished,
    // Config changes
    SessionNameChanged(String),
    SessionKindChanged(u32),
    CustomCommandChanged(String),
    PersistenceChanged(u32),
    AccessScopeChanged(u32),
    AuthModeChanged(u32),
    PasswordChanged(String),
    GenerateSecret,
    SecurityModeChanged(u32),
    CustomHostnameChanged(String),
    CustomCertChanged(String),
    CustomKeyChanged(String),
    ToggleReadOnlyDefault(bool),
    ToggleAutoStart(bool),
    PortChanged(u16),
    // Active actions
    CopyUrl,
    CopyGeneratedSecret,
    OpenBrowser,
    ShowQrModal,
    ConnectTailscale,
    RefreshStatus,
    StatusRefreshed {
        is_running: bool,
        tailscale: TailscaleInfo,
        deps: DependencyStatus,
        sessions: Vec<SessionSummary>,
        lan_ip: Option<String>,
        mdns_host: String,
    },
    RevokeAllAccess,
    RequestFreshReset,
    DismissError,
    // Sessions tab
    GenerateObserverToken(String),
    ObserverTokenGenerated(String, String),
    ShowObserverQr(String, String),
    CopyObserverLink(String, String),
    OpenSessionBrowser(String),
    RestartSession(String),
    StopSession(String),
    ConfirmDeleteSession(String),
    DeleteSessionConfirmed(String),
    NewSessionNameChanged(String),
    CreateNewSession,
    ActionMessage(String),
}

#[relm4::component]
impl SimpleComponent for AppModel {
    type Init = ();
    type Input = AppMsg;
    type Output = ();

    view! {
        adw::ApplicationWindow {
            set_title: Some("Scry"),
            set_default_width: 620,
            set_default_height: 780,

            connect_close_request[sender] => move |_| {
                let _ = &sender;
                let cfg = AppConfig::load();
                SessionManager::cleanup_on_gui_exit(cfg.persistence_mode);
                gtk4::glib::Propagation::Proceed
            },

            #[name = "toolbar"]
            adw::ToolbarView {
                #[wrap(Some)]
                #[name = "stack"]
                set_content = &adw::ViewStack {
                    // ==========================================
                    // TAB 1: TERMINAL SHARING
                    // ==========================================
                    #[name = "page_terminal"]
                    add = &adw::PreferencesPage {
                        // Error Banner Group
                        adw::PreferencesGroup {
                            #[watch]
                            set_visible: model.error_banner.is_some(),

                            adw::ActionRow {
                                set_title: "Action Needed",
                                #[watch]
                                set_subtitle: model.error_banner.as_deref().unwrap_or(""),
                                add_prefix = &gtk4::Image {
                                    set_icon_name: Some("dialog-warning-symbolic"),
                                    add_css_class: "error",
                                    set_valign: gtk4::Align::Center,
                                },
                                add_suffix = &gtk4::Button {
                                    set_icon_name: "window-close-symbolic",
                                    add_css_class: "flat",
                                    set_valign: gtk4::Align::Center,
                                    connect_clicked => AppMsg::DismissError,
                                }
                            }
                        },

                        // Generated Secret Banner (shown once after auto-generation)
                        adw::PreferencesGroup {
                            #[watch]
                            set_visible: model.is_running && model.generated_secret_banner.is_some(),

                            adw::ActionRow {
                                set_title: "Generated Access Credential",
                                #[watch]
                                set_subtitle: &format!(
                                    "Save this now — it will not be shown again: {}",
                                    model.generated_secret_banner.as_deref().unwrap_or("")
                                ),
                                add_prefix = &gtk4::Image {
                                    set_icon_name: Some("dialog-password-symbolic"),
                                    add_css_class: "accent",
                                    set_valign: gtk4::Align::Center,
                                },
                                add_suffix = &gtk4::Button {
                                    set_icon_name: "edit-copy-symbolic",
                                    set_tooltip_text: Some("Copy Credential"),
                                    add_css_class: "flat",
                                    set_valign: gtk4::Align::Center,
                                    connect_clicked => AppMsg::CopyGeneratedSecret,
                                }
                            }
                        },

                        // Section 1: Active Sharing Status
                        adw::PreferencesGroup {
                            set_title: "Active Terminal Sharing",
                            #[watch]
                            set_visible: model.is_running && !model.is_creating,

                            adw::ActionRow {
                                set_title: "Status: Online",
                                #[watch]
                                set_subtitle: &format!(
                                    "Session: {} • Port: {} • {}",
                                    model.config.session_name,
                                    model.config.port,
                                    access_scope_short(model.config.access_scope)
                                ),

                                add_prefix = &gtk4::Image {
                                    set_icon_name: Some("network-wireless-symbolic"),
                                    add_css_class: "success",
                                    set_valign: gtk4::Align::Center,
                                },

                                add_suffix = &gtk4::Button {
                                    set_label: "Stop Sharing",
                                    add_css_class: "destructive-action",
                                    set_valign: gtk4::Align::Center,
                                    connect_clicked => AppMsg::StopSharing,
                                }
                            },

                            adw::ActionRow {
                                set_title: "Sharing Address",
                                #[watch]
                                set_subtitle: &model.current_url,

                                add_suffix = &gtk4::Box {
                                    set_orientation: gtk4::Orientation::Horizontal,
                                    set_spacing: 6,
                                    set_valign: gtk4::Align::Center,

                                    gtk4::Button {
                                        set_icon_name: "edit-copy-symbolic",
                                        set_tooltip_text: Some("Copy Sharing URL"),
                                        add_css_class: "flat",
                                        set_valign: gtk4::Align::Center,
                                        connect_clicked => AppMsg::CopyUrl,
                                    },
                                    gtk4::Button {
                                        set_icon_name: "camera-photo-symbolic",
                                        set_tooltip_text: Some("Show QR Code"),
                                        add_css_class: "flat",
                                        set_valign: gtk4::Align::Center,
                                        connect_clicked => AppMsg::ShowQrModal,
                                    },
                                    gtk4::Button {
                                        set_icon_name: "web-browser-symbolic",
                                        set_tooltip_text: Some("Open in Browser"),
                                        add_css_class: "flat",
                                        set_valign: gtk4::Align::Center,
                                        connect_clicked => AppMsg::OpenBrowser,
                                    }
                                }
                            },

                            adw::ActionRow {
                                set_title: "Security & Access Control",
                                #[watch]
                                set_subtitle: &format!(
                                    "Auth: {} • Mode: {}",
                                    auth_mode_label(model.config.auth_mode),
                                    if model.config.read_only_default { "View Only" } else { "Full Control" }
                                ),

                                add_suffix = &gtk4::Button {
                                    set_label: "Revoke All Access",
                                    set_tooltip_text: Some("Disconnect all browsers and invalidate existing links"),
                                    set_valign: gtk4::Align::Center,
                                    connect_clicked => AppMsg::RevokeAllAccess,
                                }
                            }
                        },

                        // Section 2: Creation in Progress
                        adw::PreferencesGroup {
                            set_title: "Starting Terminal Sharing...",
                            #[watch]
                            set_visible: model.is_creating,

                            adw::ActionRow {
                                set_title: "Preparing Environment",
                                #[watch]
                                set_subtitle: if model.progress_fraction >= 1.0 {
                                    "Ready!"
                                } else {
                                    "Configuring terminal, security, and network..."
                                },
                                add_prefix = &gtk4::Spinner {
                                    #[watch]
                                    set_spinning: model.is_creating,
                                    set_valign: gtk4::Align::Center,
                                }
                            },

                            adw::PreferencesRow {
                                set_activatable: false,
                                #[wrap(Some)]
                                set_child = &gtk4::Box {
                                    set_orientation: gtk4::Orientation::Vertical,
                                    set_spacing: 10,
                                    set_margin_top: 12,
                                    set_margin_bottom: 12,
                                    set_margin_start: 16,
                                    set_margin_end: 16,

                                    gtk4::ProgressBar {
                                        set_hexpand: true,
                                        #[watch]
                                        set_fraction: model.progress_fraction,
                                        set_show_text: false,
                                    },

                                    gtk4::ScrolledWindow {
                                        set_min_content_height: 110,
                                        set_max_content_height: 160,
                                        set_hscrollbar_policy: gtk4::PolicyType::Never,

                                        gtk4::Label {
                                            set_margin_all: 10,
                                            set_wrap: true,
                                            set_xalign: 0.0,
                                            set_yalign: 0.0,
                                            add_css_class: "monospace",
                                            add_css_class: "caption",
                                            #[watch]
                                            set_label: &model.status_log.join("\n"),
                                        }
                                    }
                                }
                            }
                        },

                        // Section 3: Terminal Session Setup (Offline)
                        adw::PreferencesGroup {
                            set_title: "Terminal Session",
                            set_description: Some("Choose what to share and give it a recognizable name."),
                            #[watch]
                            set_visible: !model.is_running && !model.is_creating,

                            #[name(session_name_entry)]
                            adw::EntryRow {
                                set_title: "Session Name",
                                #[track = "model.config.session_name != session_name_entry.text().as_str()"]
                                set_text: &model.config.session_name,
                                connect_changed[sender] => move |entry| {
                                    sender.input(AppMsg::SessionNameChanged(entry.text().to_string()));
                                }
                            },

                            #[name(session_kind_combo)]
                            adw::ComboRow {
                                set_title: "What to Share",
                                set_subtitle: "Regular terminal, persistent workspace, or a specific command (e.g. Claude Code)",
                                set_model: Some(&gtk4::StringList::new(&[
                                    "Regular Terminal (Default Shell)",
                                    "Persistent Workspace (Multi-tab / Reboot-resilient)",
                                    "Specific Command or AI Session",
                                ])),
                                #[track = "session_kind_to_idx(model.config.session_kind) != session_kind_combo.selected()"]
                                set_selected: session_kind_to_idx(model.config.session_kind),
                                connect_selected_notify[sender] => move |row| {
                                    sender.input(AppMsg::SessionKindChanged(row.selected()));
                                }
                            },

                            #[name(custom_cmd_entry)]
                            adw::EntryRow {
                                set_title: "Command to Run (e.g. claude, opencode, htop)",
                                #[watch]
                                set_visible: model.config.session_kind == SessionKind::Command,
                                #[track = "model.config.custom_command != custom_cmd_entry.text().as_str()"]
                                set_text: &model.config.custom_command,
                                connect_changed[sender] => move |entry| {
                                    sender.input(AppMsg::CustomCommandChanged(entry.text().to_string()));
                                }
                            },

                            #[name(persistence_combo)]
                            adw::ComboRow {
                                set_title: "Keep Session Running",
                                #[watch]
                                set_subtitle: persistence_description(model.config.persistence_mode),
                                set_model: Some(&gtk4::StringList::new(&[
                                    "Until I stop it manually (recommended)",
                                    "Until the terminal is closed",
                                    "Until I close Scry",
                                    "Temporary (stop when disconnected)",
                                ])),
                                #[track = "persistence_to_idx(model.config.persistence_mode) != persistence_combo.selected()"]
                                set_selected: persistence_to_idx(model.config.persistence_mode),
                                connect_selected_notify[sender] => move |row| {
                                    sender.input(AppMsg::PersistenceChanged(row.selected()));
                                }
                            },
                        },

                        // Section 4: Who Can Access My Terminal? (Offline)
                        adw::PreferencesGroup {
                            set_title: "Who Can Access My Terminal?",
                            #[watch]
                            set_visible: !model.is_running && !model.is_creating,

                            #[name(access_scope_combo)]
                            adw::ComboRow {
                                set_title: "Access Scope",
                                #[watch]
                                set_subtitle: access_scope_description(model.config.access_scope),
                                set_model: Some(&gtk4::StringList::new(&[
                                    "Only this computer",
                                    "Devices on my home/local network",
                                    "Anywhere on the internet",
                                ])),
                                #[track = "access_scope_to_idx(model.config.access_scope) != access_scope_combo.selected()"]
                                set_selected: access_scope_to_idx(model.config.access_scope),
                                connect_selected_notify[sender] => move |row| {
                                    sender.input(AppMsg::AccessScopeChanged(row.selected()));
                                }
                            },

                            adw::ActionRow {
                                set_title: "Tailscale Setup Required",
                                #[watch]
                                set_subtitle: if !model.tailscale_info.is_installed {
                                    "Install Tailscale to enable encrypted remote access from anywhere"
                                } else {
                                    "Sign in to Tailscale to get your private HTTPS remote address"
                                },
                                #[watch]
                                set_visible: model.config.access_scope == AccessScope::Internet && !model.tailscale_info.is_logged_in,

                                add_suffix = &gtk4::Button {
                                    set_label: "Connect Tailscale",
                                    add_css_class: "suggested-action",
                                    set_valign: gtk4::Align::Center,
                                    #[watch]
                                    set_sensitive: model.tailscale_info.is_installed,
                                    connect_clicked => AppMsg::ConnectTailscale,
                                }
                            }
                        },

                        // Section 5: Security & Authentication (Offline)
                        adw::PreferencesGroup {
                            set_title: "Password & Access Control",
                            set_description: Some("Anyone with access can run commands on your computer. Always use a strong password or PIN."),
                            #[watch]
                            set_visible: !model.is_running && !model.is_creating,

                            #[name(auth_mode_combo)]
                            adw::ComboRow {
                                set_title: "Authentication",
                                #[watch]
                                set_subtitle: if model.config.access_scope != AccessScope::Localhost {
                                    "Required when sharing on your network or the internet"
                                } else if model.has_saved_password {
                                    "A password/PIN is already saved (leave blank below to keep it)"
                                } else {
                                    "Choose how users sign in to your terminal"
                                },
                                set_model: Some(&gtk4::StringList::new(&[
                                    "Require a password (recommended)",
                                    "Require a PIN",
                                    "No password (only this computer)",
                                ])),
                                #[track = "auth_mode_to_idx(model.config.auth_mode) != auth_mode_combo.selected()"]
                                set_selected: auth_mode_to_idx(model.config.auth_mode),
                                connect_selected_notify[sender] => move |row| {
                                    sender.input(AppMsg::AuthModeChanged(row.selected()));
                                }
                            },

                            #[name(password_entry)]
                            adw::PasswordEntryRow {
                                #[watch]
                                set_title: if model.config.auth_mode == AuthMode::Pin {
                                    if model.has_saved_password { "New PIN (leave blank to keep current)" } else { "Enter PIN (or click Generate)" }
                                } else {
                                    if model.has_saved_password { "New Password (leave blank to keep current)" } else { "Enter Password (or click Generate)" }
                                },
                                #[watch]
                                set_visible: model.config.auth_mode != AuthMode::None,
                                #[track = "model.password_input != password_entry.text().as_str()"]
                                set_text: &model.password_input,
                                connect_changed[sender] => move |entry| {
                                    sender.input(AppMsg::PasswordChanged(entry.text().to_string()));
                                },

                                add_suffix = &gtk4::Button {
                                    set_label: "Generate",
                                    set_tooltip_text: Some("Generate a secure random credential"),
                                    set_valign: gtk4::Align::Center,
                                    connect_clicked => AppMsg::GenerateSecret,
                                }
                            },

                            #[name(readonly_switch)]
                            adw::SwitchRow {
                                set_title: "View-Only Access by Default",
                                set_subtitle: "Viewers can watch terminal output but cannot type commands",
                                #[track = "model.config.read_only_default != readonly_switch.is_active()"]
                                set_active: model.config.read_only_default,
                                connect_active_notify[sender] => move |row| {
                                    sender.input(AppMsg::ToggleReadOnlyDefault(row.is_active()));
                                }
                            },
                        },

                        // Section 6: Advanced Settings (Offline)
                        adw::PreferencesGroup {
                            #[watch]
                            set_visible: !model.is_running && !model.is_creating,

                            adw::ExpanderRow {
                                set_title: "Advanced Settings",
                                set_subtitle: "Custom sharing address, HTTPS certificates, port, and boot behavior",

                                #[name(boot_row)]
                                add_row = &adw::SwitchRow {
                                    set_title: "Keep Running After Reboot",
                                    set_subtitle: "Enable systemd background service and user lingering",
                                    #[watch]
                                    set_sensitive: matches!(model.config.persistence_mode, PersistenceMode::Manual | PersistenceMode::UntilTerminalCloses),
                                    #[track = "model.config.auto_start_on_boot != boot_row.is_active()"]
                                    set_active: model.config.auto_start_on_boot,
                                    connect_active_notify[sender] => move |row| {
                                        sender.input(AppMsg::ToggleAutoStart(row.is_active()));
                                    }
                                },

                                #[name(custom_host_entry)]
                                add_row = &adw::EntryRow {
                                    set_title: "Custom Hostname (optional)",
                                    #[track = "model.config.custom_hostname != custom_host_entry.text().as_str()"]
                                    set_text: &model.config.custom_hostname,
                                    connect_changed[sender] => move |entry| {
                                        sender.input(AppMsg::CustomHostnameChanged(entry.text().to_string()));
                                    }
                                },

                                #[name(security_combo)]
                                add_row = &adw::ComboRow {
                                    set_title: "Connection Security (HTTPS)",
                                    set_subtitle: "Automatic uses Tailscale HTTPS for internet; Local HTTPS creates a self-signed cert",
                                    set_model: Some(&gtk4::StringList::new(&[
                                        "Automatic (recommended)",
                                        "Local HTTPS Certificate (self-signed)",
                                        "Use Existing Certificate",
                                    ])),
                                    #[track = "security_mode_to_idx(model.config.security_mode) != security_combo.selected()"]
                                    set_selected: security_mode_to_idx(model.config.security_mode),
                                    connect_selected_notify[sender] => move |row| {
                                        sender.input(AppMsg::SecurityModeChanged(row.selected()));
                                    }
                                },

                                #[name(cert_path_entry)]
                                add_row = &adw::EntryRow {
                                    set_title: "Certificate Path (.crt / .pem)",
                                    #[watch]
                                    set_visible: model.config.security_mode == SecurityMode::ExistingCert,
                                    #[track = "model.config.custom_cert_path != cert_path_entry.text().as_str()"]
                                    set_text: &model.config.custom_cert_path,
                                    connect_changed[sender] => move |entry| {
                                        sender.input(AppMsg::CustomCertChanged(entry.text().to_string()));
                                    }
                                },

                                #[name(key_path_entry)]
                                add_row = &adw::EntryRow {
                                    set_title: "Private Key Path (.key)",
                                    #[watch]
                                    set_visible: model.config.security_mode == SecurityMode::ExistingCert,
                                    #[track = "model.config.custom_key_path != key_path_entry.text().as_str()"]
                                    set_text: &model.config.custom_key_path,
                                    connect_changed[sender] => move |entry| {
                                        sender.input(AppMsg::CustomKeyChanged(entry.text().to_string()));
                                    }
                                },

                                add_row = &adw::ActionRow {
                                    set_title: "Listening Port",
                                    set_subtitle: "Local TCP port for the web terminal server (default: 8082)",
                                    #[name(port_spin)]
                                    add_suffix = &gtk4::SpinButton {
                                        set_range: (1024.0, 65535.0),
                                        set_increments: (1.0, 100.0),
                                        set_digits: 0,
                                        set_valign: gtk4::Align::Center,
                                        set_width_chars: 6,
                                        #[track = "model.config.port as f64 != port_spin.value()"]
                                        set_value: model.config.port as f64,
                                        connect_value_changed[sender] => move |spin| {
                                            sender.input(AppMsg::PortChanged(spin.value() as u16));
                                        }
                                    }
                                },

                                add_row = &adw::ActionRow {
                                    set_title: "Network & Dependencies",
                                    #[watch]
                                    set_subtitle: &format!(
                                        "mDNS: {} • LAN IP: {} • Tailscale: {} • Zellij: {}",
                                        model.mdns_host,
                                        model.lan_ip.as_deref().unwrap_or("Unavailable"),
                                        model.tailscale_info.fqdn.as_deref().unwrap_or("Not connected"),
                                        if model.deps.zellij_installed { "Installed" } else { "Not installed" }
                                    ),
                                }
                            }
                        },

                        // Section 7: Start Sharing Button (Offline)
                        adw::PreferencesGroup {
                            #[watch]
                            set_visible: !model.is_running && !model.is_creating,

                            gtk4::Box {
                                set_orientation: gtk4::Orientation::Vertical,
                                set_halign: gtk4::Align::Center,
                                set_margin_top: 8,
                                set_margin_bottom: 16,

                                gtk4::Button {
                                    set_label: "Start Sharing",
                                    add_css_class: "suggested-action",
                                    add_css_class: "pill",
                                    set_width_request: 260,
                                    set_height_request: 48,
                                    connect_clicked => AppMsg::StartSharing,
                                }
                            }
                        }
                    },

                    // ==========================================
                    // TAB 2: SESSIONS MANAGER
                    // ==========================================
                    #[name = "page_sessions"]
                    add = &adw::PreferencesPage {
                        adw::PreferencesGroup {
                            set_title: "Terminal Sessions",
                            set_description: Some("Manage active sessions, open in browser, share view-only links, or remove sessions."),

                            #[name = "sessions_box"]
                            gtk4::ListBox {
                                add_css_class: "boxed-list",
                            }
                        },

                        adw::PreferencesGroup {
                            set_title: "Create Additional Session",
                            set_description: Some("Start another terminal session while sharing is active."),
                            #[watch]
                            set_visible: model.is_running,

                            #[name(new_session_entry)]
                            adw::EntryRow {
                                set_title: "New Session Name",
                                #[track = "model.new_session_name != new_session_entry.text().as_str()"]
                                set_text: &model.new_session_name,
                                connect_changed[sender] => move |entry| {
                                    sender.input(AppMsg::NewSessionNameChanged(entry.text().to_string()));
                                },

                                add_suffix = &gtk4::Button {
                                    set_label: "Create Session",
                                    add_css_class: "suggested-action",
                                    set_valign: gtk4::Align::Center,
                                    connect_clicked => AppMsg::CreateNewSession,
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let style_manager = adw::StyleManager::default();
        style_manager.set_color_scheme(adw::ColorScheme::ForceDark);
        gtk4::Window::set_default_icon_name("org.lilith.Scry");

        let config = AppConfig::load();
        let is_running = SessionManager::is_sharing_active();
        let tailscale_info = TailscaleManager::get_info(config.port);
        let deps = NetworkManager::check_dependencies();
        let sessions = if is_running {
            DaemonClient::list_sessions()
        } else {
            Vec::new()
        };
        let has_saved_password = CredentialsStore::load().has_password();
        let current_url = NetworkManager::compute_sharing_url(&config, &tailscale_info);
        let lan_ip = NetworkManager::get_lan_ip();
        let mdns_host = NetworkManager::get_mdns_hostname();

        let model = AppModel {
            config,
            is_running,
            is_creating: false,
            progress_fraction: 0.0,
            status_log: Vec::new(),
            error_banner: None,
            generated_secret_banner: None,
            has_saved_password,
            tailscale_info,
            deps,
            current_url,
            lan_ip,
            mdns_host,
            password_input: String::new(),
            new_session_name: "work-session".to_string(),
            sessions,
            sessions_dirty: Cell::new(true),
        };

        let widgets = view_output!();

        let header = adw::HeaderBar::new();

        let reset_btn = gtk4::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text("Reset Configuration & Credentials")
            .css_classes(["flat"])
            .valign(gtk4::Align::Center)
            .build();
        {
            let s = sender.clone();
            reset_btn.connect_clicked(move |_| s.input(AppMsg::RequestFreshReset));
        }
        header.pack_start(&reset_btn);

        let refresh_btn = gtk4::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Refresh Status")
            .css_classes(["flat"])
            .valign(gtk4::Align::Center)
            .build();
        {
            let s = sender.clone();
            refresh_btn.connect_clicked(move |_| s.input(AppMsg::RefreshStatus));
        }
        header.pack_end(&refresh_btn);

        let about_btn = gtk4::Button::builder()
            .icon_name("help-about-symbolic")
            .tooltip_text("About Scry")
            .css_classes(["flat"])
            .valign(gtk4::Align::Center)
            .build();
        about_btn.connect_clicked(|btn| {
            let about = adw::AboutDialog::builder()
                .application_name("Scry")
                .application_icon("org.lilith.Scry")
                .version(env!("CARGO_PKG_VERSION"))
                .developer_name("BlancoBAM")
                .website("https://github.com/BlancoBAM/Scry")
                .issue_url("https://github.com/BlancoBAM/Scry/issues")
                .license_type(gtk4::License::MitX11)
                .comments("Simple, secure, unified web terminal sharing for Linux.")
                .build();
            about.present(Some(btn));
        });
        header.pack_end(&about_btn);

        let switcher = adw::ViewSwitcher::new();
        switcher.set_stack(Some(&widgets.stack));
        switcher.set_policy(adw::ViewSwitcherPolicy::Wide);
        header.set_title_widget(Some(&switcher));

        widgets.toolbar.add_top_bar(&header);

        let p1 = widgets.stack.page(&widgets.page_terminal);
        p1.set_name(Some("terminal"));
        p1.set_title(Some("Share"));
        p1.set_icon_name(Some("utilities-terminal-symbolic"));

        let p2 = widgets.stack.page(&widgets.page_sessions);
        p2.set_name(Some("sessions"));
        p2.set_title(Some("Sessions"));
        p2.set_icon_name(Some("view-list-symbolic"));

        ComponentParts { model, widgets }
    }

    fn post_view() {
        if !model.sessions_dirty.get() {
            return;
        }
        model.sessions_dirty.set(false);

        while let Some(child) = widgets.sessions_box.first_child() {
            widgets.sessions_box.remove(&child);
        }

        if model.sessions.is_empty() {
            let empty_row = adw::ActionRow::builder()
                .title(if model.is_running {
                    "No Active Sessions"
                } else {
                    "Sharing is Stopped"
                })
                .subtitle(if model.is_running {
                    "Create a session below to start working"
                } else {
                    "Click Start Sharing in the Share tab to begin"
                })
                .build();
            widgets.sessions_box.append(&empty_row);
            return;
        }

        for session in &model.sessions {
            let status_label = match session.status {
                SessionStatus::Running => "Running",
                SessionStatus::Exited => "Exited",
                SessionStatus::Stopped => "Stopped",
            };
            let subtitle = format!(
                "{} • {} client(s) • {} • Last activity: {}",
                status_label, session.client_count, session.command, session.last_activity
            );

            let expander = adw::ExpanderRow::builder()
                .title(&session.name)
                .subtitle(&subtitle)
                .build();

            let icon = gtk4::Image::builder()
                .icon_name(if session.status == SessionStatus::Running {
                    "utilities-terminal-symbolic"
                } else {
                    "system-shutdown-symbolic"
                })
                .valign(gtk4::Align::Center)
                .build();
            if session.status == SessionStatus::Running {
                icon.add_css_class("success");
            }
            expander.add_prefix(&icon);

            // Observer / View-Only sub-row
            let obs_row = adw::ActionRow::builder()
                .title("View-Only Observer Link")
                .build();

            if let Some(ref token) = session.observer_token {
                obs_row.set_subtitle("View-only access link is active");
                let btn_box = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk4::Align::Center)
                    .build();

                let copy_btn = gtk4::Button::builder()
                    .icon_name("edit-copy-symbolic")
                    .tooltip_text("Copy View-Only Link")
                    .css_classes(["flat"])
                    .build();
                {
                    let s = sender.clone();
                    let name = session.name.clone();
                    let tok = token.clone();
                    copy_btn.connect_clicked(move |_| {
                        s.input(AppMsg::CopyObserverLink(name.clone(), tok.clone()));
                    });
                }

                let qr_btn = gtk4::Button::builder()
                    .icon_name("camera-photo-symbolic")
                    .tooltip_text("Show View-Only QR Code")
                    .css_classes(["flat"])
                    .build();
                {
                    let s = sender.clone();
                    let name = session.name.clone();
                    let tok = token.clone();
                    qr_btn.connect_clicked(move |_| {
                        s.input(AppMsg::ShowObserverQr(name.clone(), tok.clone()));
                    });
                }

                let regen_btn = gtk4::Button::builder()
                    .icon_name("view-refresh-symbolic")
                    .tooltip_text("Regenerate View-Only Link")
                    .css_classes(["flat"])
                    .build();
                {
                    let s = sender.clone();
                    let name = session.name.clone();
                    regen_btn.connect_clicked(move |_| {
                        s.input(AppMsg::GenerateObserverToken(name.clone()));
                    });
                }

                btn_box.append(&copy_btn);
                btn_box.append(&qr_btn);
                btn_box.append(&regen_btn);
                obs_row.add_suffix(&btn_box);
            } else {
                obs_row.set_subtitle("Generate a read-only link so others can watch without typing");
                let gen_btn = gtk4::Button::builder()
                    .label("Generate Link")
                    .css_classes(["suggested-action"])
                    .valign(gtk4::Align::Center)
                    .build();
                {
                    let s = sender.clone();
                    let name = session.name.clone();
                    gen_btn.connect_clicked(move |_| {
                        s.input(AppMsg::GenerateObserverToken(name.clone()));
                    });
                }
                obs_row.add_suffix(&gen_btn);
            }
            expander.add_row(&obs_row);

            // Session Controls sub-row
            let ctrl_row = adw::ActionRow::builder()
                .title("Session Actions")
                .subtitle(&format!("Created: {}", session.created_at))
                .build();

            let ctrl_box = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk4::Align::Center)
                .build();

            let open_btn = gtk4::Button::builder()
                .icon_name("web-browser-symbolic")
                .tooltip_text("Open Session in Browser")
                .css_classes(["flat"])
                .build();
            {
                let s = sender.clone();
                let name = session.name.clone();
                open_btn.connect_clicked(move |_| {
                    s.input(AppMsg::OpenSessionBrowser(name.clone()));
                });
            }

            let restart_btn = gtk4::Button::builder()
                .label("Restart")
                .build();
            {
                let s = sender.clone();
                let name = session.name.clone();
                restart_btn.connect_clicked(move |_| {
                    s.input(AppMsg::RestartSession(name.clone()));
                });
            }

            let stop_btn = gtk4::Button::builder()
                .label("Stop")
                .css_classes(["warning"])
                .build();
            {
                let s = sender.clone();
                let name = session.name.clone();
                stop_btn.connect_clicked(move |_| {
                    s.input(AppMsg::StopSession(name.clone()));
                });
            }

            let del_btn = gtk4::Button::builder()
                .label("Delete")
                .css_classes(["destructive-action"])
                .build();
            {
                let s = sender.clone();
                let name = session.name.clone();
                del_btn.connect_clicked(move |_| {
                    s.input(AppMsg::ConfirmDeleteSession(name.clone()));
                });
            }

            ctrl_box.append(&open_btn);
            ctrl_box.append(&restart_btn);
            ctrl_box.append(&stop_btn);
            ctrl_box.append(&del_btn);
            ctrl_row.add_suffix(&ctrl_box);
            expander.add_row(&ctrl_row);

            widgets.sessions_box.append(&expander);
        }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            AppMsg::StartSharing => {
                self.error_banner = None;
                self.generated_secret_banner = None;
                self.is_creating = true;
                self.progress_fraction = 0.05;
                self.status_log = vec!["Preparing terminal sharing...".to_string()];

                let config = self.config.clone();
                let secret = self.password_input.clone();
                let s = sender.clone();

                thread::spawn(move || {
                    let res = SessionManager::start_sharing(&config, &secret, |frac, msg| {
                        s.input(AppMsg::ProgressUpdate(frac, msg));
                    });
                    s.input(AppMsg::SharingFinished(
                        res.success,
                        res.generated_secret,
                        res.message,
                    ));
                });
            }

            AppMsg::ProgressUpdate(frac, log) => {
                self.progress_fraction = frac;
                self.status_log.push(log);
            }

            AppMsg::SharingFinished(success, generated_secret, message) => {
                self.is_creating = false;
                self.is_running = success;
                if success {
                    self.password_input.clear();
                    self.has_saved_password = CredentialsStore::load().has_password();
                    self.generated_secret_banner = generated_secret;
                    self.status_log.push(message);
                } else {
                    self.error_banner = Some(message);
                }
                sender.input(AppMsg::RefreshStatus);
            }

            AppMsg::StopSharing => {
                let cfg = self.config.clone();
                let s = sender.clone();
                thread::spawn(move || {
                    SessionManager::stop_sharing(&cfg);
                    s.input(AppMsg::StoppedFinished);
                });
            }

            AppMsg::StoppedFinished => {
                self.is_running = false;
                self.generated_secret_banner = None;
                sender.input(AppMsg::RefreshStatus);
            }

            AppMsg::SessionNameChanged(name) => {
                let clean = sanitize_session_name(&name);
                if !clean.is_empty() && self.config.session_name != clean {
                    self.config.session_name = clean;
                    let _ = self.config.save();
                }
            }

            AppMsg::SessionKindChanged(idx) => {
                let kind = idx_to_session_kind(idx);
                if self.config.session_kind != kind {
                    self.config.session_kind = kind;
                    let _ = self.config.save();
                }
            }

            AppMsg::CustomCommandChanged(cmd) => {
                if self.config.custom_command != cmd {
                    self.config.custom_command = cmd;
                    let _ = self.config.save();
                }
            }

            AppMsg::PersistenceChanged(idx) => {
                let p = idx_to_persistence(idx);
                if self.config.persistence_mode != p {
                    self.config.persistence_mode = p;
                    let _ = self.config.save();
                }
            }

            AppMsg::AccessScopeChanged(idx) => {
                let scope = idx_to_access_scope(idx);
                if self.config.access_scope != scope {
                    self.config.access_scope = scope;
                    self.config.enforce_invariants();
                    let _ = self.config.save();
                    self.current_url =
                        NetworkManager::compute_sharing_url(&self.config, &self.tailscale_info);
                }
            }

            AppMsg::AuthModeChanged(idx) => {
                let mut mode = idx_to_auth_mode(idx);
                if self.config.access_scope != AccessScope::Localhost && mode == AuthMode::None {
                    mode = AuthMode::Password;
                    self.error_banner = Some(
                        "Password or PIN protection is required when sharing over a network."
                            .to_string(),
                    );
                }
                if self.config.auth_mode != mode {
                    self.config.auth_mode = mode;
                    let _ = self.config.save();
                }
            }

            AppMsg::PasswordChanged(pw) => {
                if self.password_input != pw {
                    self.password_input = pw;
                }
            }

            AppMsg::GenerateSecret => {
                self.password_input = match self.config.auth_mode {
                    AuthMode::Pin => generate_secure_pin(6),
                    _ => generate_secure_password(12),
                };
            }

            AppMsg::SecurityModeChanged(idx) => {
                let sec = idx_to_security_mode(idx);
                if self.config.security_mode != sec {
                    self.config.security_mode = sec;
                    let _ = self.config.save();
                    self.current_url =
                        NetworkManager::compute_sharing_url(&self.config, &self.tailscale_info);
                }
            }

            AppMsg::CustomHostnameChanged(host) => {
                if self.config.custom_hostname != host {
                    self.config.custom_hostname = host;
                    let _ = self.config.save();
                    self.current_url =
                        NetworkManager::compute_sharing_url(&self.config, &self.tailscale_info);
                }
            }

            AppMsg::CustomCertChanged(path) => {
                if self.config.custom_cert_path != path {
                    self.config.custom_cert_path = path;
                    let _ = self.config.save();
                }
            }

            AppMsg::CustomKeyChanged(path) => {
                if self.config.custom_key_path != path {
                    self.config.custom_key_path = path;
                    let _ = self.config.save();
                }
            }

            AppMsg::ToggleReadOnlyDefault(ro) => {
                if self.config.read_only_default != ro {
                    self.config.read_only_default = ro;
                    let _ = self.config.save();
                }
            }

            AppMsg::ToggleAutoStart(auto_start) => {
                if self.config.auto_start_on_boot != auto_start {
                    self.config.auto_start_on_boot = auto_start;
                    let _ = self.config.save();
                }
            }

            AppMsg::PortChanged(port) => {
                if self.config.port != port && port >= 1024 {
                    self.config.port = port;
                    let _ = self.config.save();
                    self.current_url =
                        NetworkManager::compute_sharing_url(&self.config, &self.tailscale_info);
                }
            }

            AppMsg::CopyUrl => {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&self.current_url);
                }
            }

            AppMsg::CopyGeneratedSecret => {
                if let Some(ref sec) = self.generated_secret_banner {
                    if let Some(display) = gdk::Display::default() {
                        display.clipboard().set_text(sec);
                    }
                }
            }

            AppMsg::OpenBrowser => {
                let url = if self.config.access_scope == AccessScope::Internet
                    && self.tailscale_info.fqdn.is_some()
                {
                    self.current_url.clone()
                } else {
                    NetworkManager::get_local_browser_url(&self.config)
                };
                let _ = Command::new("xdg-open").arg(&url).spawn();
            }

            AppMsg::ShowQrModal => {
                show_qr_dialog(&self.current_url, "Scan to Open Terminal");
            }

            AppMsg::ConnectTailscale => {
                if let Err(e) = TailscaleManager::launch_login_in_browser() {
                    self.error_banner = Some(e);
                }
            }

            AppMsg::RefreshStatus => {
                let port = self.config.port;
                let s = sender.clone();
                thread::spawn(move || {
                    let is_running = SessionManager::is_sharing_active();
                    let tailscale = TailscaleManager::get_info(port);
                    let deps = NetworkManager::check_dependencies();
                    let sessions = if is_running {
                        DaemonClient::list_sessions()
                    } else {
                        Vec::new()
                    };
                    let lan_ip = NetworkManager::get_lan_ip();
                    let mdns_host = NetworkManager::get_mdns_hostname();
                    s.input(AppMsg::StatusRefreshed {
                        is_running,
                        tailscale,
                        deps,
                        sessions,
                        lan_ip,
                        mdns_host,
                    });
                });
            }

            AppMsg::StatusRefreshed {
                is_running,
                tailscale,
                deps,
                sessions,
                lan_ip,
                mdns_host,
            } => {
                self.is_running = is_running;
                self.tailscale_info = tailscale;
                self.deps = deps;
                self.sessions = sessions;
                self.lan_ip = lan_ip;
                self.mdns_host = mdns_host;
                self.has_saved_password = CredentialsStore::load().has_password();
                self.current_url =
                    NetworkManager::compute_sharing_url(&self.config, &self.tailscale_info);
                self.sessions_dirty.set(true);
            }

            AppMsg::RevokeAllAccess => {
                let s = sender.clone();
                thread::spawn(move || {
                    let _ = DaemonClient::send(&DaemonRequest::RevokeAllAccess);
                    s.input(AppMsg::RefreshStatus);
                });
            }

            AppMsg::RequestFreshReset => {
                let cfg = self.config.clone();
                SessionManager::stop_sharing(&cfg);
                let _ = SystemdManager::remove_service_unit();
                let _ = CredentialsStore::reset();
                let _ = AppConfig::reset();

                self.config = AppConfig::default();
                self.is_running = false;
                self.is_creating = false;
                self.password_input.clear();
                self.has_saved_password = false;
                self.generated_secret_banner = None;
                self.error_banner = None;
                self.progress_fraction = 0.0;
                self.status_log = vec!["Configuration and credentials reset.".to_string()];
                self.sessions.clear();
                self.sessions_dirty.set(true);
                self.current_url =
                    NetworkManager::compute_sharing_url(&self.config, &self.tailscale_info);
            }

            AppMsg::DismissError => {
                self.error_banner = None;
            }

            AppMsg::GenerateObserverToken(name) => {
                let s = sender.clone();
                thread::spawn(move || {
                    if let Ok(DaemonResponse::ObserverToken { name, token }) =
                        DaemonClient::send(&DaemonRequest::GenerateObserverToken { name })
                    {
                        s.input(AppMsg::ObserverTokenGenerated(name, token));
                    }
                });
            }

            AppMsg::ObserverTokenGenerated(_name, _token) => {
                sender.input(AppMsg::RefreshStatus);
            }

            AppMsg::CopyObserverLink(name, token) => {
                let base = self.current_url.trim_end_matches('/');
                let link = format!("{}/s/{}?observer={}", base, name, token);
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&link);
                }
            }

            AppMsg::ShowObserverQr(name, token) => {
                let base = self.current_url.trim_end_matches('/');
                let link = format!("{}/s/{}?observer={}", base, name, token);
                show_qr_dialog(&link, &format!("View-Only Link: {}", name));
            }

            AppMsg::OpenSessionBrowser(name) => {
                let base = if self.config.access_scope == AccessScope::Internet
                    && self.tailscale_info.fqdn.is_some()
                {
                    self.current_url.trim_end_matches('/').to_string()
                } else {
                    NetworkManager::get_local_browser_url(&self.config)
                        .trim_end_matches('/')
                        .to_string()
                };
                let url = format!("{}/s/{}", base, name);
                let _ = Command::new("xdg-open").arg(&url).spawn();
            }

            AppMsg::RestartSession(name) => {
                let s = sender.clone();
                thread::spawn(move || {
                    let _ = DaemonClient::send(&DaemonRequest::RestartSession { name });
                    s.input(AppMsg::RefreshStatus);
                });
            }

            AppMsg::StopSession(name) => {
                let s = sender.clone();
                thread::spawn(move || {
                    let _ = DaemonClient::send(&DaemonRequest::StopSession { name });
                    s.input(AppMsg::RefreshStatus);
                });
            }

            AppMsg::ConfirmDeleteSession(name) => {
                let s = sender.clone();
                let dialog = adw::AlertDialog::builder()
                    .heading(format!("Delete Session '{}'?", name))
                    .body("This will terminate the running terminal process and remove the session.")
                    .build();
                dialog.add_response("cancel", "Cancel");
                dialog.add_response("delete", "Delete Session");
                dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
                dialog.set_default_response(Some("cancel"));
                dialog.set_close_response("cancel");
                let sess_name = name.clone();
                dialog.connect_response(None, move |_, resp| {
                    if resp == "delete" {
                        s.input(AppMsg::DeleteSessionConfirmed(sess_name.clone()));
                    }
                });
                dialog.present(None::<&gtk4::Widget>);
            }

            AppMsg::DeleteSessionConfirmed(name) => {
                let s = sender.clone();
                thread::spawn(move || {
                    let _ = DaemonClient::send(&DaemonRequest::DeleteSession { name });
                    s.input(AppMsg::RefreshStatus);
                });
            }

            AppMsg::NewSessionNameChanged(name) => {
                if self.new_session_name != name {
                    self.new_session_name = name;
                }
            }

            AppMsg::CreateNewSession => {
                let clean = sanitize_session_name(&self.new_session_name);
                let name = if clean.is_empty() {
                    format!("session-{}", self.sessions.len() + 1)
                } else {
                    clean
                };
                let kind = self.config.session_kind;
                let custom_command = self.config.custom_command.clone();
                let persistence = self.config.persistence_mode;
                let ro = self.config.read_only_default;
                let s = sender.clone();
                thread::spawn(move || {
                    if let Ok(DaemonResponse::Error { message }) =
                        DaemonClient::send(&DaemonRequest::CreateSession {
                            name,
                            kind,
                            custom_command,
                            persistence,
                            read_only_default: ro,
                        })
                    {
                        s.input(AppMsg::ActionMessage(message));
                    }
                    s.input(AppMsg::RefreshStatus);
                });
                self.new_session_name = format!("session-{}", self.sessions.len() + 2);
            }

            AppMsg::ActionMessage(msg) => {
                self.error_banner = Some(msg);
            }
        }
    }
}

fn show_qr_dialog(url: &str, title: &str) {
    if let Ok(png_bytes) = QrGenerator::generate_png_bytes(url) {
        let gbytes = gtk4::glib::Bytes::from(&png_bytes);
        let texture = gdk::Texture::from_bytes(&gbytes).ok();

        let window = adw::Window::builder()
            .title(title)
            .default_width(360)
            .default_height(430)
            .modal(true)
            .build();

        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(16)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .halign(gtk4::Align::Center)
            .build();

        let picture = gtk4::Picture::builder()
            .width_request(260)
            .height_request(260)
            .can_shrink(false)
            .build();

        if let Some(tex) = texture {
            picture.set_paintable(Some(&tex));
        }

        let label = gtk4::Label::builder()
            .label(url)
            .wrap(true)
            .selectable(true)
            .css_classes(["caption", "dim-label"])
            .build();

        container.append(&picture);
        container.append(&label);
        window.set_content(Some(&container));
        window.present();
    }
}

fn session_kind_to_idx(k: SessionKind) -> u32 {
    match k {
        SessionKind::Shell => 0,
        SessionKind::Workspace => 1,
        SessionKind::Command => 2,
    }
}

fn idx_to_session_kind(i: u32) -> SessionKind {
    match i {
        1 => SessionKind::Workspace,
        2 => SessionKind::Command,
        _ => SessionKind::Shell,
    }
}

fn persistence_to_idx(p: PersistenceMode) -> u32 {
    match p {
        PersistenceMode::Manual => 0,
        PersistenceMode::UntilTerminalCloses => 1,
        PersistenceMode::UntilGuiCloses => 2,
        PersistenceMode::Temporary => 3,
    }
}

fn idx_to_persistence(i: u32) -> PersistenceMode {
    match i {
        1 => PersistenceMode::UntilTerminalCloses,
        2 => PersistenceMode::UntilGuiCloses,
        3 => PersistenceMode::Temporary,
        _ => PersistenceMode::Manual,
    }
}

fn persistence_description(p: PersistenceMode) -> &'static str {
    match p {
        PersistenceMode::Manual => "Stays running in the background even if you close browsers, close Scry, or log out.",
        PersistenceMode::UntilTerminalCloses => "Stays running until you exit the shell or command inside the terminal.",
        PersistenceMode::UntilGuiCloses => "Runs while Scry is open and stops cleanly when you close the Scry window.",
        PersistenceMode::Temporary => "Automatically stops 30 seconds after all browser tabs disconnect.",
    }
}

fn access_scope_to_idx(s: AccessScope) -> u32 {
    match s {
        AccessScope::Localhost => 0,
        AccessScope::LocalNetwork => 1,
        AccessScope::Internet => 2,
    }
}

fn idx_to_access_scope(i: u32) -> AccessScope {
    match i {
        0 => AccessScope::Localhost,
        2 => AccessScope::Internet,
        _ => AccessScope::LocalNetwork,
    }
}

fn access_scope_short(s: AccessScope) -> &'static str {
    match s {
        AccessScope::Localhost => "This Computer Only",
        AccessScope::LocalNetwork => "Local Network",
        AccessScope::Internet => "Internet (Tailscale HTTPS)",
    }
}

fn access_scope_description(s: AccessScope) -> &'static str {
    match s {
        AccessScope::Localhost => "Only applications running on this computer can access the terminal.",
        AccessScope::LocalNetwork => "Phones, tablets, and computers on your Wi-Fi/LAN can access your terminal.",
        AccessScope::Internet => "Encrypted HTTPS access from anywhere in the world via Tailscale Funnel.",
    }
}

fn auth_mode_to_idx(a: AuthMode) -> u32 {
    match a {
        AuthMode::Password => 0,
        AuthMode::Pin => 1,
        AuthMode::None => 2,
    }
}

fn idx_to_auth_mode(i: u32) -> AuthMode {
    match i {
        1 => AuthMode::Pin,
        2 => AuthMode::None,
        _ => AuthMode::Password,
    }
}

fn auth_mode_label(a: AuthMode) -> &'static str {
    match a {
        AuthMode::Password => "Password",
        AuthMode::Pin => "PIN",
        AuthMode::None => "Localhost Only (No Password)",
    }
}

fn security_mode_to_idx(s: SecurityMode) -> u32 {
    match s {
        SecurityMode::Automatic => 0,
        SecurityMode::LocalHttps => 1,
        SecurityMode::ExistingCert => 2,
    }
}

fn idx_to_security_mode(i: u32) -> SecurityMode {
    match i {
        1 => SecurityMode::LocalHttps,
        2 => SecurityMode::ExistingCert,
        _ => SecurityMode::Automatic,
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("daemon") {
        if let Err(e) = daemon::run_daemon() {
            eprintln!("Scry daemon error: {}", e);
            std::process::exit(1);
        }
        return;
    }

    DesktopIntegration::ensure_installed();
    let app = RelmApp::new("org.lilith.Scry");
    app.run::<AppModel>(());
}
