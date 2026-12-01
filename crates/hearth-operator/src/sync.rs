//! Publishing what the gateway reads: teams and their limits, API keys, agent tokens.

use std::collections::HashMap;

use anyhow::Result;
use hearth_core::auth::hash_key;
use k8s_openapi::api::core::v1::Secret;
use kube::api::ListParams;

use crate::{AGENT_LABEL, Operator, TEAM_LABEL};

/// `label` value → secret value of `data.<key>`, for Secrets carrying `label`.
fn labelled_values(secrets: &[Secret], label: &str, key: &str) -> Vec<(String, String)> {
    secrets
        .iter()
        .filter_map(|s| {
            let owner = s.metadata.labels.as_ref()?.get(label)?.clone();
            let value = s.data.as_ref()?.get(key)?;
            Some((owner, String::from_utf8_lossy(&value.0).trim().to_string()))
        })
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

impl Operator {
    pub async fn sync_teams_and_tokens(&self) -> Result<()> {
        let mut admins = Vec::new();
        for team in self.teams.list(&ListParams::default()).await?.items {
            let name = team.metadata.name.clone().unwrap_or_default();
            self.store
                .set_team_limit(&name, team.spec.max_sessions)
                .await?;
            if team.spec.admin {
                admins.push(name);
            }
        }
        self.store.replace_admin_teams(&admins).await?;
        let keys: HashMap<String, String> = {
            let secrets = self
                .secrets
                .list(&ListParams::default().labels(TEAM_LABEL))
                .await?
                .items;
            labelled_values(&secrets, TEAM_LABEL, "key")
                .into_iter()
                .map(|(team, key)| (hash_key(&key), team))
                .collect()
        };
        self.store.replace_api_keys(&keys).await?;
        let tokens: HashMap<String, String> = {
            let secrets = self
                .secrets
                .list(&ListParams::default().labels(AGENT_LABEL))
                .await?
                .items;
            labelled_values(&secrets, AGENT_LABEL, "token")
                .into_iter()
                .map(|(host, t)| (hash_key(&t), host))
                .collect()
        };
        self.store.replace_agent_tokens(&tokens).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::ByteString;
    use std::collections::BTreeMap;

    fn secret(label: &str, owner: &str, key: &str, value: &str) -> Secret {
        let mut s = Secret::default();
        s.metadata.labels = Some(BTreeMap::from([(label.to_string(), owner.to_string())]));
        s.data = Some(BTreeMap::from([(
            key.to_string(),
            ByteString(value.as_bytes().to_vec()),
        )]));
        s
    }

    #[test]
    fn reads_labelled_secret_values_and_skips_empty_ones() {
        let secrets = vec![
            secret(TEAM_LABEL, "qa", "key", "hth_1\n"),
            secret(TEAM_LABEL, "web", "key", ""),
            secret(AGENT_LABEL, "mac-1", "token", "t"),
        ];
        assert_eq!(
            labelled_values(&secrets, TEAM_LABEL, "key"),
            vec![("qa".into(), "hth_1".into())]
        );
        assert_eq!(
            labelled_values(&secrets, AGENT_LABEL, "token"),
            vec![("mac-1".into(), "t".into())]
        );
    }
}
