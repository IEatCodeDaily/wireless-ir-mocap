//! Preserve explicit command transport intent, even in a merged registry row.
//! Registry merging by logical ID is not proof that USB and IP are one device.
use mocap_io::NodeState;

pub(crate) fn resolve(
    nodes: &[NodeState],
    key: &str,
) -> Result<(Option<String>, Option<String>), String> {
    let stable_id = key.strip_prefix("id:")
        .map(|value| value.parse::<u8>().map_err(|_| format!("invalid node ID: {key}")))
        .transpose()?;
    let network_key = key.strip_prefix("net@").unwrap_or(key);
    let explicit_network = key.starts_with("net@") || key.parse::<std::net::IpAddr>().is_ok();
    let matches: Vec<_> = nodes.iter().filter(|node| {
        if let Some(id) = stable_id {
            node.node_id == Some(id)
        } else if explicit_network {
            node.ip.as_deref() == Some(network_key)
        } else {
            node.usb_port.as_deref() == Some(key)
        }
    }).collect();
    let node = match matches.as_slice() {
        [node] => *node,
        [] => return Err(format!("node not found: {key}")),
        _ => return Err(format!("ambiguous command target: {key}")),
    };
    if stable_id.is_none() {
        if explicit_network {
            return Ok((None, node.ip.clone()));
        }
        return Ok((node.usb_port.clone(), None));
    }
    Ok((node.usb_port.clone(), node.ip.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mocap_io::Connection;

    fn merged(id: u8, port: &str, ip: &str) -> NodeState {
        NodeState { key: port.into(), role: "NODE".into(), node_id: Some(id),
            ip: Some(ip.into()), usb_port: Some(port.into()),
            connection: Connection::Both, status: None }
    }

    #[test]
    fn explicit_network_target_cannot_select_incorrect_cached_uart() {
        // Observed recovery failure: physical node3 on COM69 advertised ID0,
        // so the registry attached it to healthy network node0.
        let nodes = [merged(0, "COM69", "192.168.137.143")];
        for key in ["net@192.168.137.143", "192.168.137.143"] {
            assert_eq!(resolve(&nodes, key).unwrap(),
                (None, Some("192.168.137.143".into())));
        }
    }

    #[test]
    fn explicit_uart_target_has_no_network_fallback() {
        let nodes = [merged(0, "COM69", "192.168.137.143")];
        assert_eq!(resolve(&nodes, "COM69").unwrap(), (Some("COM69".into()), None));
    }

    #[test]
    fn duplicate_ids_are_ambiguous_but_explicit_endpoints_remain_selectable() {
        let nodes = [merged(0, "COM69", "192.168.137.143"),
                     merged(0, "COM70", "192.168.137.213")];
        assert!(resolve(&nodes, "id:0").unwrap_err().contains("ambiguous"));
        assert_eq!(resolve(&nodes, "net@192.168.137.213").unwrap(),
            (None, Some("192.168.137.213".into())));
    }

    #[test]
    fn duplicate_endpoint_rows_fail_closed() {
        let nodes = [merged(0, "COM69", "192.168.137.143"),
                     merged(1, "COM70", "192.168.137.143")];
        assert!(resolve(&nodes, "net@192.168.137.143").is_err());
    }

    #[test]
    fn stale_display_key_cannot_override_or_replace_the_requested_endpoint() {
        let mut node = merged(3, "COM69", "192.168.137.213");
        node.key = "net@192.168.137.143".into();
        assert!(resolve(&[node], "net@192.168.137.143").is_err());
        let mut node = merged(3, "COM69", "192.168.137.213");
        node.usb_port = None;
        assert!(resolve(&[node], "COM69").is_err());
        let mut node = merged(3, "COM69", "192.168.137.213");
        node.key = "net@192.168.137.213".into();
        node.ip = None;
        assert!(resolve(&[node], "net@192.168.137.213").is_err());
    }

    #[test]
    fn logical_id_retains_existing_transport_policy_and_missing_target_fails() {
        let nodes = [merged(3, "COM69", "192.168.137.213")];
        assert_eq!(resolve(&nodes, "id:3").unwrap(),
            (Some("COM69".into()), Some("192.168.137.213".into())));
        for key in ["id:4", "id:256", "id:garbage", "net@192.168.137.144", "COM70"] {
            assert!(resolve(&nodes, key).is_err());
        }
    }
}
