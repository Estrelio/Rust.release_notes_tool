use std::path::PathBuf;

/// How the tool authenticates to the Claude API, read from the environment in the same order as
/// Anthropic's SDKs: an API key, then an OAuth access token, then Workload Identity Federation.
/// None of them is ever taken from a command-line argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credentials {
    /// `ANTHROPIC_API_KEY`, sent as `x-api-key`.
    ApiKey(String),
    /// `ANTHROPIC_AUTH_TOKEN`, sent as a bearer token; for example from
    /// `ant auth print-credentials --access-token` after `ant auth login`.
    AuthToken(String),
    /// Workload Identity Federation: an identity token from the CI provider, exchanged for a
    /// short-lived access token.
    Federation(Federation),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Federation {
    /// `ANTHROPIC_FEDERATION_RULE_ID`, the `fdrl_...` rule.
    pub rule_id: String,
    /// `ANTHROPIC_ORGANIZATION_ID`, the organization UUID.
    pub organization_id: String,
    pub identity_token: IdentityToken,
    /// `ANTHROPIC_SERVICE_ACCOUNT_ID`, optional: the rule decides the service account.
    pub service_account_id: Option<String>,
    /// `ANTHROPIC_WORKSPACE_ID`, needed only when the rule covers more than one workspace.
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityToken {
    /// `ANTHROPIC_IDENTITY_TOKEN`, the identity token itself.
    Value(String),
    /// `ANTHROPIC_IDENTITY_TOKEN_FILE`, a file that holds the identity token.
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialsLookup {
    Found(Credentials),
    /// No credential variable is set.
    Missing,
    /// Some Workload Identity Federation variables are set and these are not.
    IncompleteFederation {
        missing: Vec<&'static str>,
    },
}

const API_KEY: &str = "ANTHROPIC_API_KEY";
const AUTH_TOKEN: &str = "ANTHROPIC_AUTH_TOKEN";
const FEDERATION_RULE_ID: &str = "ANTHROPIC_FEDERATION_RULE_ID";
const ORGANIZATION_ID: &str = "ANTHROPIC_ORGANIZATION_ID";
const IDENTITY_TOKEN: &str = "ANTHROPIC_IDENTITY_TOKEN";
const IDENTITY_TOKEN_FILE: &str = "ANTHROPIC_IDENTITY_TOKEN_FILE";
const SERVICE_ACCOUNT_ID: &str = "ANTHROPIC_SERVICE_ACCOUNT_ID";
const WORKSPACE_ID: &str = "ANTHROPIC_WORKSPACE_ID";

/// Reads the credentials through `variable`, which returns an environment variable's value.
/// An empty or blank value counts as unset.
pub fn read_credentials(variable: impl Fn(&str) -> Option<String>) -> CredentialsLookup {
    let read = |name: &str| variable(name).filter(|value| !value.trim().is_empty());

    if let Some(api_key) = read(API_KEY) {
        return CredentialsLookup::Found(Credentials::ApiKey(api_key));
    }
    if let Some(auth_token) = read(AUTH_TOKEN) {
        return CredentialsLookup::Found(Credentials::AuthToken(auth_token));
    }

    let identity_token = match (read(IDENTITY_TOKEN), read(IDENTITY_TOKEN_FILE)) {
        (Some(token), _) => Some(IdentityToken::Value(token)),
        (None, Some(path)) => Some(IdentityToken::File(PathBuf::from(path))),
        (None, None) => None,
    };

    match (
        read(FEDERATION_RULE_ID),
        read(ORGANIZATION_ID),
        identity_token,
    ) {
        (None, None, None) => CredentialsLookup::Missing,
        (Some(rule_id), Some(organization_id), Some(identity_token)) => {
            CredentialsLookup::Found(Credentials::Federation(Federation {
                rule_id,
                organization_id,
                identity_token,
                service_account_id: read(SERVICE_ACCOUNT_ID),
                workspace_id: read(WORKSPACE_ID),
            }))
        }
        (rule_id, organization_id, identity_token) => {
            let missing = [
                (rule_id.is_none(), FEDERATION_RULE_ID),
                (organization_id.is_none(), ORGANIZATION_ID),
                (
                    identity_token.is_none(),
                    "ANTHROPIC_IDENTITY_TOKEN or ANTHROPIC_IDENTITY_TOKEN_FILE",
                ),
            ]
            .into_iter()
            .filter_map(|(is_missing, name)| is_missing.then_some(name))
            .collect();
            CredentialsLookup::IncompleteFederation { missing }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn lookup(variables: &[(&str, &str)]) -> CredentialsLookup {
        let variables: HashMap<String, String> = variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        read_credentials(|name| variables.get(name).cloned())
    }

    const FEDERATION: [(&str, &str); 3] = [
        (FEDERATION_RULE_ID, "fdrl_1"),
        (ORGANIZATION_ID, "org-uuid"),
        (IDENTITY_TOKEN_FILE, "/tmp/token"),
    ];

    #[test]
    fn prefers_an_api_key_then_an_auth_token_then_federation() {
        let all = [
            &[(API_KEY, "key"), (AUTH_TOKEN, "token")][..],
            &FEDERATION[..],
        ]
        .concat();
        assert_eq!(
            lookup(&all),
            CredentialsLookup::Found(Credentials::ApiKey("key".to_owned()))
        );

        let without_key = [
            &[(API_KEY, " "), (AUTH_TOKEN, "token")][..],
            &FEDERATION[..],
        ]
        .concat();
        assert_eq!(
            lookup(&without_key),
            CredentialsLookup::Found(Credentials::AuthToken("token".to_owned()))
        );

        assert_eq!(
            lookup(&FEDERATION),
            CredentialsLookup::Found(Credentials::Federation(Federation {
                rule_id: "fdrl_1".to_owned(),
                organization_id: "org-uuid".to_owned(),
                identity_token: IdentityToken::File(PathBuf::from("/tmp/token")),
                service_account_id: None,
                workspace_id: None,
            }))
        );
    }

    #[test]
    fn prefers_the_identity_token_value_to_its_file_and_reads_the_optional_ids() {
        let variables = [
            &FEDERATION[..],
            &[
                (IDENTITY_TOKEN, "jwt"),
                (WORKSPACE_ID, "wrkspc_1"),
                (SERVICE_ACCOUNT_ID, "svac_1"),
            ][..],
        ]
        .concat();

        let federation = match lookup(&variables) {
            CredentialsLookup::Found(Credentials::Federation(federation)) => federation,
            other => panic!("expected federation credentials, got {other:?}"),
        };
        assert_eq!(
            federation.identity_token,
            IdentityToken::Value("jwt".to_owned())
        );
        assert_eq!(federation.workspace_id.as_deref(), Some("wrkspc_1"));
        assert_eq!(federation.service_account_id.as_deref(), Some("svac_1"));
    }

    #[test]
    fn reports_nothing_set_and_names_the_missing_federation_variables() {
        assert_eq!(lookup(&[]), CredentialsLookup::Missing);
        assert_eq!(
            lookup(&[(FEDERATION_RULE_ID, "fdrl_1")]),
            CredentialsLookup::IncompleteFederation {
                missing: vec![
                    ORGANIZATION_ID,
                    "ANTHROPIC_IDENTITY_TOKEN or ANTHROPIC_IDENTITY_TOKEN_FILE"
                ],
            }
        );
    }
}
