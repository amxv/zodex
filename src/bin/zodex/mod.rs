include!("prelude.rs");
include!("command.rs");
include!("operator_upgrade.rs");
include!("mac_move.rs");
include!("local.rs");
include!("dispatch.rs");
include!("credentials.rs");
include!("sprite_services.rs");
include!("proxy_worker.rs");
include!("proxy_keymaster.rs");
include!("cloudflare_agent.rs");
include!("sprite_connect.rs");
include!("sprite_proxy.rs");
include!("sprite_health.rs");
include!("sprite_setup.rs");
include!("github_device.rs");
include!("github_mode.rs");
include!("status.rs");

#[cfg(test)]
mod tests {
    include!("tests/sprite_services.rs");
    include!("tests/github_access_and_registry.rs");
    include!("tests/proxy_worker.rs");
    include!("tests/proxy_setup.rs");
    include!("tests/sprite_setup.rs");
}
