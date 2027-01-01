use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use log::{info, warn};
use tokio::process::{Child, Command};
use tokio::time::sleep;

use crate::config::{ANY_BAND, write_preferring_2_4_ghz};
use crate::{
    DEFAULT_CRASH_LOG_DIR, DEFAULT_DHCP_LEASE_PATH, DEFAULT_IW_BIN, DEFAULT_UDHCPC_HOOK_PATH,
    DEFAULT_WPA_BIN, DEFAULT_WPA_CONF_PATH, ERR_CREATE_STA, HOSTAPD_CONF, STA_IFACE,
    UDHCPC_HOOK_SCRIPT, WifiConfig,
};

pub(crate) const TX_STALL_THRESHOLD: u32 = 3;
/// Unanswered pings in a row, one per poll, before reconnecting
pub(crate) const GATEWAY_LOSS_THRESHOLD: u32 = 4;

pub(crate) struct WifiClient {
    pub(crate) iface: String,
    pub(crate) wpa_bin: String,
    pub(crate) hostapd_conf: String,
    pub(crate) wpa_child: Option<Child>,
    pub(crate) dhcp_child: Option<Child>,
    pub(crate) rt_table: u32,
    pub(crate) dns_servers: Vec<String>,
    pub(crate) saved_resolv: Option<String>,
    pub(crate) last_tx_packets: Option<u64>,
    pub(crate) last_rx_packets: Option<u64>,
    pub(crate) tx_stall_count: u32,
    pub(crate) gateway: Option<String>,
    /// Whether the gateway has answered a ping since we connected. Some never do.
    pub(crate) gateway_answers: bool,
    pub(crate) gateway_loss_count: u32,
    pub(crate) udhcpc_hook_path: String,
    pub(crate) dhcp_lease_path: String,
    pub(crate) wpa_conf_path: String,
    pub(crate) prefer_2_4_ghz: bool,
    /// Whether wpa_supplicant has the configuration for that
    knows_preference: bool,
    looked_for_2_4_ghz_at: Option<Instant>,
    looks_for_2_4_ghz: u32,
    pub(crate) ctrl_interface: String,
    pub(crate) iw_bin: String,
    pub(crate) udhcpc_bin: String,
    pub(crate) crash_log_dir: String,
}

const PREFERRING_CONF_PATH: &str = "/tmp/rayhunter-wpa.conf";
/// How many seconds to only look on 2.4 GHz. It takes about 9 to find it.
const PREFER_FOR: u32 = 15;
const JOIN_WITHIN: u32 = 30;

/// How long to wait before looking for 2.4 GHz again. Each time takes the radio
/// away for some seconds.
fn look_again_after(looks: u32) -> Duration {
    Duration::from_secs(if looks < 5 { 60 } else { 600 })
}

/// From the output of `wpa_cli status`. There's none while it isn't connected.
fn is_on_5_ghz(status: &str) -> bool {
    let value = |key| status.lines().find_map(|line| line.strip_prefix(key));
    value("wpa_state=") == Some("COMPLETED")
        && value("freq=").is_some_and(|mhz| mhz.parse().is_ok_and(|mhz: u32| mhz > 3000))
}

impl WifiClient {
    pub(crate) fn new(dns_servers: Vec<String>, config: &WifiConfig) -> Self {
        WifiClient {
            iface: STA_IFACE.to_string(),
            wpa_bin: config
                .wpa_supplicant_bin
                .clone()
                .unwrap_or_else(|| DEFAULT_WPA_BIN.to_string()),
            hostapd_conf: config
                .hostapd_conf
                .clone()
                .unwrap_or_else(|| HOSTAPD_CONF.to_string()),
            wpa_child: None,
            dhcp_child: None,
            rt_table: 100,
            dns_servers,
            saved_resolv: None,
            last_tx_packets: None,
            last_rx_packets: None,
            tx_stall_count: 0,
            gateway: None,
            gateway_answers: false,
            gateway_loss_count: 0,
            udhcpc_hook_path: config
                .udhcpc_hook_path
                .clone()
                .unwrap_or_else(|| DEFAULT_UDHCPC_HOOK_PATH.to_string()),
            dhcp_lease_path: config
                .dhcp_lease_path
                .clone()
                .unwrap_or_else(|| DEFAULT_DHCP_LEASE_PATH.to_string()),
            prefer_2_4_ghz: config.prefer_2_4_ghz,
            knows_preference: false,
            looked_for_2_4_ghz_at: None,
            looks_for_2_4_ghz: 0,
            ctrl_interface: config
                .ctrl_interface
                .clone()
                .unwrap_or_else(|| "/var/run/wpa_supplicant".to_string()),
            wpa_conf_path: config
                .wpa_conf_path
                .clone()
                .unwrap_or_else(|| DEFAULT_WPA_CONF_PATH.to_string()),
            iw_bin: config
                .iw_bin
                .clone()
                .unwrap_or_else(|| DEFAULT_IW_BIN.to_string()),
            udhcpc_bin: config
                .udhcpc_bin
                .clone()
                .unwrap_or_else(|| "udhcpc".to_string()),
            crash_log_dir: config
                .crash_log_dir
                .clone()
                .unwrap_or_else(|| DEFAULT_CRASH_LOG_DIR.to_string()),
        }
    }

    pub(crate) async fn start(&mut self) -> Result<()> {
        self.gateway = None;
        self.gateway_answers = false;
        self.gateway_loss_count = 0;
        self.wait_for_interface().await?;
        self.set_managed_mode().await?;
        self.start_wpa_supplicant().await?;
        self.start_dhcp().await?;
        self.setup_routing().await?;
        self.allow_inbound().await;
        Ok(())
    }

    pub(crate) async fn stop(&mut self) {
        if let Some(mut child) = self.wpa_child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        if let Some(mut child) = self.dhcp_child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        self.remove_inbound().await;
        self.cleanup_routing().await;
        self.interface_down().await;

        crate::routing::restore_cellular_default().await;

        if let Some(resolv) = self.saved_resolv.take() {
            let _ = Command::new("umount")
                .arg("/etc/resolv.conf")
                .status()
                .await;
            let _ = tokio::fs::write("/etc/resolv.conf", resolv).await;
        }
    }

    async fn create_sta_interface(&self) -> Result<()> {
        let out = Command::new(&self.iw_bin)
            .args([
                "dev",
                crate::AP_IFACE,
                "interface",
                "add",
                &self.iface,
                "type",
                "managed",
            ])
            .output()
            .await;
        if let Ok(ref o) = out
            && o.status.success()
        {
            return Ok(());
        }
        info!("direct managed creation failed, trying P2P_CLIENT workaround");
        let out = Command::new(&self.iw_bin)
            .args([
                "dev",
                crate::AP_IFACE,
                "interface",
                "add",
                &self.iface,
                "type",
                "__p2pcl",
            ])
            .output()
            .await?;
        if !out.status.success() {
            bail!(
                "{ERR_CREATE_STA} ({}): {}",
                self.iface,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let out = Command::new(&self.iw_bin)
            .args(["dev", &self.iface, "set", "type", "managed"])
            .output()
            .await?;
        if !out.status.success() {
            bail!(
                "{ERR_CREATE_STA} ({}: set type managed): {}",
                self.iface,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    async fn wait_for_interface(&self) -> Result<()> {
        if !Path::new(&format!("/sys/class/net/{}", self.iface)).exists() {
            info!("{} not found, attempting to create it", self.iface);
            self.create_sta_interface().await?;
        }
        for _ in 0..30 {
            if Path::new(&format!("/sys/class/net/{}", self.iface)).exists() {
                return Ok(());
            }
            sleep(Duration::from_secs(1)).await;
        }
        bail!("{} not found after 30s", self.iface);
    }

    async fn set_managed_mode(&self) -> Result<()> {
        let out = Command::new(&self.iw_bin)
            .args(["dev", &self.iface, "set", "type", "managed"])
            .output()
            .await?;
        if !out.status.success() {
            bail!(
                "iw set type managed failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let out = Command::new("ip")
            .args(["link", "set", &self.iface, "up"])
            .output()
            .await?;
        if !out.status.success() {
            bail!(
                "ip link set up failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    }

    pub(crate) async fn start_wpa_supplicant(&mut self) -> Result<()> {
        // Kill any stale wpa_supplicant from a previous daemon run.
        // Use killall instead of pkill -f: older busybox (e.g. Moxee v1.23.2)
        // silently fails with pkill -f regex patterns.
        let _ = Command::new("killall")
            .args(["wpa_supplicant"])
            .output()
            .await;
        sleep(Duration::from_millis(500)).await;

        self.knows_preference = false;
        self.looked_for_2_4_ghz_at = Some(Instant::now());
        self.looks_for_2_4_ghz = 0;
        let has_joined = match self.join_preferring_2_4_ghz().await {
            Some(has_joined) => has_joined,
            None => {
                self.spawn_wpa_supplicant(&self.wpa_conf_path.clone())?;
                self.wait_for_association(JOIN_WITHIN).await
            }
        };
        if has_joined {
            return Ok(());
        }

        if let Some(mut child) = self.wpa_child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }

        if let Ok(out) = Command::new(&self.iw_bin)
            .args(["dev", &self.iface, "scan"])
            .output()
            .await
            && !out.status.success()
        {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if stderr.contains("I/O error") || stderr.contains("(-5)") {
                bail!("scan failed with -EIO; radio may be busy (module reload needed)");
            }
        }
        bail!("wpa_supplicant did not associate within 30s");
    }

    fn spawn_wpa_supplicant(&mut self, conf: &str) -> Result<()> {
        use std::process::Stdio;

        let child = Command::new(&self.wpa_bin)
            .args(["-i", &self.iface, "-Dnl80211", "-c", conf])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        self.wpa_child = Some(child);
        Ok(())
    }

    /// Returns nothing if it isn't wanted or doesn't work. wpa_supplicant isn't
    /// running then.
    async fn join_preferring_2_4_ghz(&mut self) -> Option<bool> {
        if !self.prefer_2_4_ghz {
            return None;
        }
        match write_preferring_2_4_ghz(&self.wpa_conf_path, PREFERRING_CONF_PATH) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(e) => {
                warn!("can't prefer 2.4 GHz: {e}");
                return None;
            }
        }
        self.spawn_wpa_supplicant(PREFERRING_CONF_PATH).ok()?;
        let has_joined = self.wait_for_association(PREFER_FOR).await;
        // also once it has joined, for when that one goes away
        if let Err(e) = self.allow_any_band().await {
            warn!("can't allow all bands, so not preferring 2.4 GHz: {e}");
            if let Some(mut child) = self.wpa_child.take() {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
            return None;
        }
        self.knows_preference = true;
        if has_joined {
            return Some(true);
        }
        info!("the network isn't on 2.4 GHz, allowing all bands");
        Some(self.wait_for_association(JOIN_WITHIN).await)
    }

    async fn allow_any_band(&self) -> Result<()> {
        let answer = self.wpa_cli(&["enable_network", ANY_BAND]).await?;
        if answer.trim() != "OK" {
            bail!("wpa_cli answered {:?}", answer.trim());
        }
        Ok(())
    }

    async fn wpa_cli(&self, args: &[&str]) -> Result<String> {
        let command = Command::new("wpa_cli")
            .args(["-p", &self.ctrl_interface, "-i", &self.iface])
            .args(args)
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(Duration::from_secs(5), command).await??;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The first look may have missed it, or it was out of reach. After a scan,
    /// wpa_supplicant goes to the network with the highest priority by itself,
    /// which is the one on 2.4 GHz.
    pub(crate) async fn look_for_2_4_ghz(&mut self) {
        let wait = look_again_after(self.looks_for_2_4_ghz);
        if !self.knows_preference
            || self
                .looked_for_2_4_ghz_at
                .is_some_and(|at| at.elapsed() < wait)
        {
            return;
        }
        self.looked_for_2_4_ghz_at = Some(Instant::now());
        match self.wpa_cli(&["status"]).await {
            Ok(status) if is_on_5_ghz(&status) => {}
            Ok(_) => {
                self.looks_for_2_4_ghz = 0;
                return;
            }
            Err(e) => return warn!("couldn't ask for the band: {e}"),
        }
        self.looks_for_2_4_ghz += 1;
        info!("on 5 GHz, looking for the network on 2.4 GHz");
        if let Err(e) = self.wpa_cli(&["scan"]).await {
            warn!("couldn't look for it: {e}");
        }
    }

    async fn wait_for_association(&self, secs: u32) -> bool {
        let operstate_path = format!("/sys/class/net/{}/operstate", self.iface);
        for i in 0..secs {
            if let Ok(state) = tokio::fs::read_to_string(&operstate_path).await
                && state.trim() == "up"
            {
                info!("wpa_supplicant associated after {}s", i + 1);
                return true;
            }
            sleep(Duration::from_secs(1)).await;
        }
        false
    }

    pub(crate) async fn start_dhcp(&mut self) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Stdio;

        let _ = tokio::fs::remove_file(&self.dhcp_lease_path).await;

        let script = UDHCPC_HOOK_SCRIPT.replacen("{}", &self.dhcp_lease_path, 1);
        tokio::fs::write(&self.udhcpc_hook_path, &script).await?;
        tokio::fs::set_permissions(
            &self.udhcpc_hook_path,
            std::fs::Permissions::from_mode(0o755),
        )
        .await?;

        let child = Command::new(&self.udhcpc_bin)
            .args([
                "-i",
                &self.iface,
                "-s",
                &self.udhcpc_hook_path,
                "-t",
                "10",
                "-A",
                "3",
                "-f",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        self.dhcp_child = Some(child);

        for _ in 0..30 {
            sleep(Duration::from_secs(1)).await;
            if tokio::fs::metadata(&self.dhcp_lease_path).await.is_ok() {
                return Ok(());
            }
        }
        bail!("DHCP did not assign an address within 30s");
    }

    pub(crate) async fn interface_down(&self) {
        let _ = Command::new("ip")
            .args(["link", "set", &self.iface, "down"])
            .output()
            .await;
    }

    /// Pings the gateway. Returns true once it has been silent for too long after
    /// having answered before.
    pub(crate) async fn gateway_lost(&mut self) -> bool {
        let (Some(gateway), Ok(ip)) = (self.gateway.clone(), self.get_interface_ip().await) else {
            return false;
        };
        let answered = Command::new("ping")
            .args(["-c", "1", "-W", "3", "-I", &ip, &gateway])
            .output()
            .await
            .is_ok_and(|out| out.status.success());
        if answered {
            self.gateway_answers = true;
            self.gateway_loss_count = 0;
        } else if self.gateway_answers {
            self.gateway_loss_count += 1;
            info!(
                "gateway didn't answer ({}/{GATEWAY_LOSS_THRESHOLD})",
                self.gateway_loss_count
            );
        }
        self.gateway_loss_count >= GATEWAY_LOSS_THRESHOLD
    }

    pub(crate) fn interface_exists(&self) -> bool {
        Path::new(&format!("/sys/class/net/{}", self.iface)).exists()
    }

    pub(crate) async fn read_tx_packets(&self) -> Option<u64> {
        let path = format!("/sys/class/net/{}/statistics/tx_packets", self.iface);
        tokio::fs::read_to_string(&path)
            .await
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    pub(crate) async fn read_rx_packets(&self) -> Option<u64> {
        let path = format!("/sys/class/net/{}/statistics/rx_packets", self.iface);
        tokio::fs::read_to_string(&path)
            .await
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    pub(crate) async fn check_tx_advancing(&self) -> bool {
        let first = self.read_tx_packets().await;
        sleep(Duration::from_secs(5)).await;
        let second = self.read_tx_packets().await;
        match (first, second) {
            (Some(a), Some(b)) => b > a,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_looks_for_2_4_ghz() {
        let on =
            |mhz| format!("bssid=02:00:00:00:00:01\nfreq={mhz}\nssid=x\nwpa_state=COMPLETED\n");
        assert!(is_on_5_ghz(&on(5745)));
        assert!(!is_on_5_ghz(&on(2437)));
        assert!(!is_on_5_ghz("wpa_state=SCANNING\n"));
        assert!(!is_on_5_ghz(&on(5745).replace("COMPLETED", "ASSOCIATING")));
        assert!(look_again_after(0) < look_again_after(5));
    }
}
