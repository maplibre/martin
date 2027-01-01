use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::str::FromStr as _;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

#[cfg(test)]
use aws_config::profile::ProfileFileRegionProvider;
use aws_credential_types::provider::{ProvideCredentials as _, SharedCredentialsProvider};
#[cfg(test)]
use aws_runtime::env_config::file::EnvConfigFiles;
use dashmap::DashMap;
use object_store::aws::{AmazonS3Builder, AmazonS3ConfigKey, AwsCredential, AwsCredentialProvider};
use object_store::azure::MicrosoftAzureBuilder;
use object_store::client::{ClientConfigKey, ClientOptions, HttpClient, HttpConnector, ReqwestConnector};
use object_store::gcp::GoogleCloudStorageBuilder;
use object_store::http::HttpBuilder;
use object_store::{CredentialProvider, ObjectStore, ObjectStoreScheme};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use tracing::{info, warn};
use url::Url;

use crate::config::file::{CollectUnrecognizedKeys, UnrecognizedValues};
use crate::config::primitives::env::{Env, OsEnv};

const AWS_CREDENTIAL_DISCOVERY_KEYS: &[AmazonS3ConfigKey] = &[
    AmazonS3ConfigKey::ContainerCredentialsRelativeUri,
    AmazonS3ConfigKey::ContainerCredentialsFullUri,
    AmazonS3ConfigKey::ContainerAuthorizationTokenFile,
    AmazonS3ConfigKey::WebIdentityTokenFile,
    AmazonS3ConfigKey::RoleArn,
    AmazonS3ConfigKey::RoleSessionName,
    AmazonS3ConfigKey::StsEndpoint,
];

// Object-store settings shared by remote PMTiles and COG sources.
#[derive(Clone, Debug, Default, Deserialize, CollectUnrecognizedKeys)]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema))]
pub struct ObjectStoreConfig {
    /// AWS SDK profile used for S3 credentials and region resolution.
    #[serde(default, alias = "aws_profile", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    pub profile: Option<String>,

    #[serde(skip)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    pub options: HashMap<String, String>,

    #[serde(skip)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    persisted_options: BTreeMap<String, serde_json::Value>,

    #[serde(skip)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    persist_profile: bool,

    #[serde(skip)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    pub aws_credentials: Option<AwsCredentialProvider>,

    #[serde(skip)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    pub(crate) http_clients: SharedHttpClients,

    #[cfg(test)]
    #[serde(skip)]
    #[cfg_attr(feature = "unstable-schemas", schemars(skip))]
    pub(crate) aws_profile_files: Option<EnvConfigFiles>,
}

impl Serialize for ObjectStoreConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.serialized_len()))?;
        self.serialize_entries(&mut map)?;
        map.end()
    }
}

fn is_sensitive_option(key: &str) -> bool {
    key.parse::<AmazonS3ConfigKey>().is_ok_and(|key| {
        matches!(
            key,
            AmazonS3ConfigKey::AccessKeyId
                | AmazonS3ConfigKey::SecretAccessKey
                | AmazonS3ConfigKey::Token
                | AmazonS3ConfigKey::ContainerAuthorizationTokenFile
                | AmazonS3ConfigKey::WebIdentityTokenFile
        ) || key.as_ref() == "aws_sse_customer_key_base64"
    }) || matches!(
        key.parse::<object_store::gcp::GoogleConfigKey>(),
        Ok(object_store::gcp::GoogleConfigKey::ServiceAccount
            | object_store::gcp::GoogleConfigKey::ServiceAccountKey
            | object_store::gcp::GoogleConfigKey::ApplicationCredentials
            | object_store::gcp::GoogleConfigKey::BearerToken)
    ) || matches!(
        key.parse::<object_store::azure::AzureConfigKey>(),
        Ok(object_store::azure::AzureConfigKey::AccessKey
            | object_store::azure::AzureConfigKey::ClientSecret
            | object_store::azure::AzureConfigKey::SasKey
            | object_store::azure::AzureConfigKey::Token
            | object_store::azure::AzureConfigKey::FederatedTokenFile
            | object_store::azure::AzureConfigKey::FabricSessionToken
            | object_store::azure::AzureConfigKey::EncryptionKey)
    )
}

#[cfg(feature = "unstable-duckdb")]
/// The name `object_store` itself knows `key` by, e.g. `region` for `aws_region`.
fn canonical_option_key(key: &str) -> String {
    key.parse::<AmazonS3ConfigKey>()
        .map(|key| key.as_ref().to_owned())
        .or_else(|_| {
            key.parse::<object_store::gcp::GoogleConfigKey>()
                .map(|key| key.as_ref().to_owned())
        })
        .or_else(|_| {
            key.parse::<object_store::azure::AzureConfigKey>()
                .map(|key| key.as_ref().to_owned())
        })
        .unwrap_or_else(|_| key.to_owned())
}

/// Any S3 credential setting: a static key pair or token, or a credential-discovery option.
fn is_credential_option(key: &str) -> bool {
    is_credential_discovery_option(key)
        || key.parse::<AmazonS3ConfigKey>().is_ok_and(|key| {
            matches!(
                key,
                AmazonS3ConfigKey::AccessKeyId | AmazonS3ConfigKey::SecretAccessKey | AmazonS3ConfigKey::Token
            )
        })
}

/// An option `object_store` resolves credentials from: web identity, container or instance metadata.
fn is_credential_discovery_option(key: &str) -> bool {
    key.parse::<AmazonS3ConfigKey>().is_ok_and(|key| {
        AWS_CREDENTIAL_DISCOVERY_KEYS.contains(&key)
            || matches!(
                key,
                AmazonS3ConfigKey::MetadataEndpoint | AmazonS3ConfigKey::ImdsV1Fallback
            )
    })
}

/// Legacy from `object_store`: a copy of its private bool parser, so the options Martin reads itself (`allow_http`, `skip_signature`, `virtual_hosted_style_request`) accept the same spellings (`1`, `true`, `on`, `yes`, `y`) that `object_store` accepts when it receives them.
pub(crate) fn is_truthy(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes" | "y")
}

fn is_proxy_option(key: &str) -> bool {
    matches!(key.parse::<ClientConfigKey>(), Ok(ClientConfigKey::ProxyUrl))
        || key
            .parse::<AmazonS3ConfigKey>()
            .is_ok_and(|key| key.as_ref() == "proxy_url")
        || key
            .parse::<object_store::gcp::GoogleConfigKey>()
            .is_ok_and(|key| key.as_ref() == "proxy_url")
        || key
            .parse::<object_store::azure::AzureConfigKey>()
            .is_ok_and(|key| key.as_ref() == "proxy_url")
}

fn serializable_option<'a>(key: &str, json_value: &'a serde_json::Value) -> Option<Cow<'a, serde_json::Value>> {
    if is_sensitive_option(key) {
        return None;
    }
    if !is_proxy_option(key) {
        return Some(Cow::Borrowed(json_value));
    }

    let serde_json::Value::String(value) = json_value else {
        return None;
    };
    let mut url = Url::parse(value).ok()?;
    if url.username().is_empty() && url.password().is_none() {
        return Some(Cow::Borrowed(json_value));
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(Cow::Owned(serde_json::Value::String(url.to_string())))
}

impl PartialEq for ObjectStoreConfig {
    fn eq(&self, other: &Self) -> bool {
        self.profile == other.profile && self.options == other.options
    }
}

impl Eq for ObjectStoreConfig {}

impl ObjectStoreConfig {
    pub(crate) fn serialized_len(&self) -> usize {
        self.persisted_options
            .iter()
            .filter(|(key, value)| serializable_option(key, value).is_some())
            .count()
            + usize::from(self.persist_profile && self.profile.is_some())
    }

    pub(crate) fn serialize_entries<M>(&self, map: &mut M) -> Result<(), M::Error>
    where
        M: SerializeMap,
    {
        if self.persist_profile
            && let Some(profile) = &self.profile
        {
            map.serialize_entry("profile", profile)?;
        }
        for (key, value) in &self.persisted_options {
            if let Some(value) = serializable_option(key, value) {
                map.serialize_entry(key, &value)?;
            }
        }
        Ok(())
    }

    pub(crate) fn prepare(&mut self, unrecognized: &mut UnrecognizedValues, namespace: &str) {
        self.persist_profile = self.profile.is_some();
        self.partition_options(unrecognized, namespace);
    }

    pub(crate) async fn finalize_runtime(&mut self, namespace: &'static str) {
        self.import_standard_aws_env(namespace);
        self.import_aws_credential_discovery_env(&OsEnv, namespace);
        self.load_aws_profile(namespace).await;
    }

    async fn load_aws_profile(&mut self, namespace: &'static str) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let loader = aws_config::defaults(aws_config::BehaviorVersion::latest()).profile_name(profile.clone());
        #[cfg(test)]
        let loader = if let Some(files) = &self.aws_profile_files {
            let region_provider = ProfileFileRegionProvider::builder()
                .profile_name(profile)
                .profile_files(files.clone())
                .build();
            loader.profile_files(files.clone()).region(region_provider)
        } else {
            loader
        };
        // The SDK's loader future is ~11 KiB for some reason -> Box
        let sdk_config = Box::pin(loader.load()).await;
        self.apply_aws_config(&sdk_config, namespace);
    }

    fn apply_aws_config(&mut self, sdk_config: &aws_config::SdkConfig, namespace: &str) {
        let has_region = ["region", "aws_region", "default_region", "aws_default_region"]
            .iter()
            .any(|key| self.options.contains_key(*key));
        if has_region {
            if namespace == "pmtiles" {
                warn!("Region from pmtiles.profile is ignored in favor of explicit PMTiles region configuration.");
            } else {
                warn!(
                    config.key = %format_args!("{namespace}.profile"),
                    "Region from profile is ignored in favor of explicit region configuration."
                );
            }
        } else if let Some(region) = sdk_config.region() {
            self.options.insert("region".to_owned(), region.as_ref().to_owned());
        }

        let has_explicit_credentials = self.options.keys().any(|key| is_credential_option(key));
        let skips_signature = self
            .options
            .iter()
            .any(|(key, value)| matches!(key.parse(), Ok(AmazonS3ConfigKey::SkipSignature)) && is_truthy(value));

        if has_explicit_credentials {
            if namespace == "pmtiles" {
                warn!(
                    "Credentials from pmtiles.profile are ignored in favor of explicit PMTiles credential-provider configuration."
                );
            } else {
                warn!(
                    config.key = %format_args!("{namespace}.profile"),
                    "Credentials from profile are ignored in favor of explicit credential-provider configuration."
                );
            }
        } else if skips_signature {
            warn!(
                config.key = %format_args!("{namespace}.profile"),
                "Credentials from profile are ignored because request signing is disabled."
            );
        } else if let Some(provider) = sdk_config.credentials_provider() {
            self.aws_credentials = Some(Arc::new(AwsSdkCredentialProvider::new(provider)));
        }
    }

    #[cfg(feature = "unstable-duckdb")]
    /// Finishes a source's own settings: takes its object-store keys out of `unrecognized`, loads
    /// its own `profile` if it has one, then fills the rest from `shared`.
    pub(crate) async fn finalize_source(
        &mut self,
        unrecognized: &mut UnrecognizedValues,
        namespace: &'static str,
        shared: &Self,
    ) {
        self.prepare(unrecognized, namespace);
        if self.profile.is_some() {
            self.finalize_runtime(namespace).await;
        }
        self.inherit(shared);
    }

    #[cfg(feature = "unstable-duckdb")]
    /// Fills every option `self` leaves unset, and the AWS credential provider, from `shared`.
    ///
    /// Options are matched by their canonical name, so `aws_region` here shadows a shared
    /// `region`. Credentials are inherited as a group: with its own `profile` or any credential
    /// key, `self` takes no credential keys and no credential provider from `shared`, so a
    /// shared `session_token` never pairs with a source's own key pair.
    fn inherit(&mut self, shared: &Self) {
        let own_credentials = self.profile.is_some() || self.options.keys().any(|key| is_credential_option(key));
        let own_keys = self
            .options
            .keys()
            .map(|key| canonical_option_key(key))
            .collect::<Vec<_>>();
        for (key, value) in &shared.options {
            if own_keys.contains(&canonical_option_key(key)) || (own_credentials && is_credential_option(key)) {
                continue;
            }
            self.options.insert(key.clone(), value.clone());
        }
        if !own_credentials && self.aws_credentials.is_none() {
            self.aws_credentials.clone_from(&shared.aws_credentials);
        }
    }

    #[cfg(feature = "unstable-duckdb")]
    /// Whether any S3 credential is configured: static keys, a `profile`, or a credential-discovery option.
    pub(crate) fn has_aws_credentials(&self) -> bool {
        self.aws_credentials.is_some() || self.options.keys().any(|key| is_credential_option(key))
    }

    /// The S3 builder for `url` with every configured option, the `profile` credentials and the
    /// shared HTTP connection pools.
    pub(crate) fn s3_builder(&self, url: &Url) -> AmazonS3Builder {
        let builder = self
            .options
            .iter()
            .fold(
                AmazonS3Builder::new().with_url(url.to_string()),
                |builder, (key, value)| match key.parse() {
                    Ok(key) => builder.with_config(key, value),
                    Err(_) => builder,
                },
            )
            .with_http_connector(self.http_clients.clone());
        match &self.aws_credentials {
            Some(credentials) => builder.with_credentials(Arc::clone(credentials)),
            None => builder,
        }
    }

    /// Builds the store for `url` like [`Self::parse_url_opts`], sending `headers` with every request.
    #[cfg(any(feature = "pmtiles", feature = "cog"))]
    pub(crate) fn parse_url_with_headers(
        &self,
        url: &Url,
        headers: &BTreeMap<String, String>,
    ) -> object_store::Result<(Box<dyn ObjectStore>, object_store::path::Path)> {
        if headers.is_empty() {
            return self.parse_url_opts(url);
        }
        let refuse = |reason: &'static str| object_store::Error::Generic {
            store: "HttpStore",
            source: reason.into(),
        };
        if !matches!(url.scheme(), "http" | "https") {
            return Err(refuse("`headers` are only supported for http and https URLs"));
        }
        // Always plain HTTP, also for a host `object_store` knows as a bucket, which signs its own requests.
        let path = object_store::path::Path::from_url_path(url.path())?;
        let headers = (&headers.clone().into_iter().collect::<HashMap<_, _>>())
            .try_into()
            .ok()
            .ok_or_else(|| refuse("`headers` contain an invalid HTTP header name or value"))?;
        let store = self.http_store(url, ClientOptions::new().with_default_headers(headers))?;
        Ok((store, path))
    }

    fn http_store(&self, url: &Url, client: ClientOptions) -> object_store::Result<Box<dyn ObjectStore>> {
        let allow_http = self.options.get("allow_http").is_some_and(|value| is_truthy(value));
        if url.scheme() == "http" && !allow_http {
            return Err(object_store::Error::Generic {
                store: "HttpStore",
                source: "plain http is refused unless `allow_http` is set to `true`".into(),
            });
        }
        // Carry the URL query onto every request: the backend stores only the origin and
        // builds per-object URLs by extending the path, so a query (e.g. a presigned or
        // token-authenticated URL) must be pinned onto the base. The fragment is auth
        // local and must never be sent.
        let mut base = url[..url::Position::BeforePath].to_string();
        if let Some(query) = url.query() {
            base.push('?');
            base.push_str(query);
        }
        let client = self
            .options
            .iter()
            .fold(client, |client, (key, value)| match key.parse() {
                Ok(key) => client.with_config(key, value),
                Err(_) => client,
            });
        let store = HttpBuilder::new()
            .with_url(base)
            .with_client_options(client)
            .with_http_connector(self.http_clients.clone())
            .build()?;
        Ok(Box::new(store))
    }

    /// Builds the store for `url`, sharing HTTP connection pools across sources.
    #[expect(clippy::wildcard_enum_match_arm, reason = "ObjectStoreScheme is non-exhaustive")]
    #[cfg_attr(
        not(any(test, feature = "pmtiles", feature = "cog")),
        expect(dead_code, reason = "only PMTiles, COG and tests build stores")
    )]
    pub(crate) fn parse_url_opts(
        &self,
        url: &Url,
    ) -> object_store::Result<(Box<dyn ObjectStore>, object_store::path::Path)> {
        macro_rules! with_options {
            ($builder:ty, $url:expr) => {
                self.options
                    .iter()
                    .fold(
                        <$builder>::new().with_url($url.to_string()),
                        |builder, (key, value)| match key.parse() {
                            Ok(key) => builder.with_config(key, value),
                            Err(_) => builder,
                        },
                    )
                    .with_http_connector(self.http_clients.clone())
            };
        }

        let (scheme, path) = ObjectStoreScheme::parse(url)?;
        let store: Box<dyn ObjectStore> = match scheme {
            ObjectStoreScheme::AmazonS3 => Box::new(self.s3_builder(url).build()?),
            ObjectStoreScheme::GoogleCloudStorage => Box::new(with_options!(GoogleCloudStorageBuilder, url).build()?),
            ObjectStoreScheme::MicrosoftAzure => Box::new(with_options!(MicrosoftAzureBuilder, url).build()?),
            ObjectStoreScheme::Http => self.http_store(url, ClientOptions::new())?,
            _ => return object_store::parse_url_opts(url, &self.options),
        };
        Ok((store, path))
    }

    fn partition_options(&mut self, unrecognized: &mut UnrecognizedValues, namespace: &str) {
        for (key, value) in unrecognized.clone() {
            let recognized = AmazonS3ConfigKey::from_str(key.as_str()).is_ok()
                || object_store::gcp::GoogleConfigKey::from_str(key.as_str()).is_ok()
                || object_store::azure::AzureConfigKey::from_str(key.as_str()).is_ok()
                || ClientConfigKey::from_str(key.as_str()).is_ok();
            if !recognized {
                continue;
            }
            unrecognized.remove(&key);
            let runtime_value = match &value {
                serde_json::Value::Bool(value) => Some(value.to_string()),
                serde_json::Value::Number(value) => Some(value.to_string()),
                serde_json::Value::String(value) => Some(value.clone()),
                value @ (serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_)) => {
                    warn!(
                        config.key = %format_args!("{namespace}.{key}"),
                        config.value = ?value,
                        "Ignoring unrecognized configuration key: only boolean, string or number values are allowed here. Please check your configuration file for typos."
                    );
                    None
                }
            };
            if let Some(runtime_value) = runtime_value {
                self.persisted_options.insert(key.clone(), value);
                self.options.insert(key, runtime_value);
            }
        }
    }

    fn import_standard_aws_env(&mut self, namespace: &str) {
        for env_key in [
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_REGION",
        ] {
            if let Ok(value) = env::var(env_key) {
                let lower = env_key.to_lowercase();
                let bare = lower.strip_prefix("aws_").unwrap_or(&lower);
                self.adopt_aws_value("Environment variable", env_key, bare, value, namespace);
            }
        }
    }

    fn adopt_aws_value(&mut self, kind: &str, key: &str, new_key: &str, value: String, namespace: &str) -> bool {
        let prefixed = format!("aws_{new_key}");
        if self.options.contains_key(new_key) {
            warn!(
                ignored.kind = %kind,
                ignored.key = %key,
                config.key = %format_args!("{namespace}.{new_key}"),
                "Value is ignored in favor of the explicit configuration value"
            );
            false
        } else if self.options.contains_key(&prefixed) {
            warn!(
                ignored.kind = %kind,
                ignored.key = %key,
                config.key = %format_args!("{namespace}.{prefixed}"),
                "Value is ignored in favor of the explicit configuration value"
            );
            false
        } else {
            self.options.insert(new_key.to_owned(), value);
            true
        }
    }

    pub(crate) fn import_aws_credential_discovery_env(&mut self, env: &impl Env, namespace: &str) {
        if self.profile.is_some() {
            return;
        }
        for key in AWS_CREDENTIAL_DISCOVERY_KEYS {
            let prefixed = key.as_ref();
            let bare = prefixed.strip_prefix("aws_").unwrap_or(prefixed);
            let env_key = prefixed.to_ascii_uppercase();
            let Some(value) = env.get_env_str(&env_key) else {
                continue;
            };
            if self.options.contains_key(prefixed) || self.options.contains_key(bare) {
                continue;
            }
            info!(
                env.key = %env_key,
                config.key = %format_args!("{namespace}.{bare}"),
                "Using environment variable for S3 credentials"
            );
            self.options.insert(bare.to_owned(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use aws_credential_types::Credentials;
    use aws_credential_types::credential_fn::provide_credentials_fn;
    use rstest::rstest;
    use serde_json::json;

    use super::*;

    fn prepared(values: impl IntoIterator<Item = (&'static str, serde_json::Value)>) -> ObjectStoreConfig {
        let mut config = ObjectStoreConfig::default();
        let mut unrecognized = values.into_iter().collect();
        config.prepare(&mut unrecognized, "pmtiles");
        assert!(unrecognized.keys().next().is_none());
        config
    }

    #[rstest]
    #[case::unset(None, false)]
    #[case::disabled(Some(json!(false)), false)]
    #[case::enabled(Some(json!(true)), true)]
    #[case::enabled_as_a_word(Some(json!("yes")), true)]
    fn plain_http_needs_allow_http(#[case] allow_http: Option<serde_json::Value>, #[case] accepted: bool) {
        let config = prepared(allow_http.map(|value| ("allow_http", value)));
        let url = Url::parse("http://example.com/tiles.pmtiles").unwrap();
        assert_eq!(config.parse_url_opts(&url).is_ok(), accepted);
    }

    #[test]
    fn saved_options_retain_their_scalar_types() {
        let config = prepared([
            ("allow_http", json!(true)),
            ("pool_max_idle_per_host", json!(7)),
            ("aws_region", json!("eu-central-1")),
        ]);

        assert_eq!(
            serde_json::to_value(config).unwrap(),
            json!({
                "allow_http": true,
                "aws_region": "eu-central-1",
                "pool_max_idle_per_host": 7,
            })
        );
    }

    #[test]
    fn saved_options_redact_s3_customer_keys() {
        let config = prepared([
            ("aws_sse_customer_key_base64", json!("first-secret")),
            ("sse_customer_key_base64", json!("second-secret")),
        ]);
        assert_eq!(serde_json::to_value(config).unwrap(), json!({}));
    }

    #[rstest]
    #[case::proxy_url("proxy_url")]
    #[case::aws_proxy_url("aws_proxy_url")]
    #[case::google_proxy_url("google_proxy_url")]
    #[case::azure_proxy_url("azure_proxy_url")]
    fn saved_options_redact_proxy_credentials(#[case] key: &'static str) {
        let config = prepared([(key, json!("http://proxy-user:proxy-password@proxy.example.com:8080"))]);
        assert_eq!(
            serde_json::to_value(config).unwrap(),
            json!({key: "http://proxy.example.com:8080/"})
        );
    }

    #[test]
    fn legacy_aws_keys_are_unrecognized() {
        let mut config = ObjectStoreConfig::default();
        let mut unrecognized = [
            ("aws_s3_force_path_style", json!(true)),
            ("force_path_style", json!(true)),
            ("aws_skip_credentials", json!(true)),
            ("aws_no_credentials", json!(true)),
        ]
        .into_iter()
        .collect::<UnrecognizedValues>();
        config.prepare(&mut unrecognized, "pmtiles");
        assert_eq!(serde_json::to_value(config).unwrap(), json!({}));
        let unrecognized = unrecognized.keys().collect::<BTreeSet<_>>();
        insta::assert_debug_snapshot!(unrecognized, @r#"
        {
            "aws_no_credentials",
            "aws_s3_force_path_style",
            "aws_skip_credentials",
            "force_path_style",
        }
        "#);
    }

    fn counting_provider(lifetime: Option<Duration>) -> (AwsSdkCredentialProvider, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let provider = SharedCredentialsProvider::new(provide_credentials_fn(move || {
            let call = counter.fetch_add(1, Ordering::SeqCst);
            async move {
                Ok(Credentials::new(
                    format!("id-{call}"),
                    "secret",
                    Some("token".to_owned()),
                    lifetime.map(|lifetime| SystemTime::now() + lifetime),
                    "test",
                ))
            }
        }));
        (AwsSdkCredentialProvider::new(provider), calls)
    }

    #[cfg(feature = "unstable-duckdb")]
    #[tokio::test]
    async fn own_key_pair_inherits_no_shared_credentials() {
        let mut shared = prepared([
            ("access_key_id", json!("shared-id")),
            ("secret_access_key", json!("shared-key")),
            ("session_token", json!("shared-token")),
            ("region", json!("eu-west-1")),
        ]);
        shared.aws_credentials = Some(Arc::new(AwsSdkCredentialProvider::new(SharedCredentialsProvider::new(
            Credentials::new("shared-id", "shared-key", None, None, "test"),
        ))));
        let mut own = ObjectStoreConfig::default();
        let mut unrecognized = [
            ("access_key_id", json!("own-id")),
            ("secret_access_key", json!("own-key")),
        ]
        .into_iter()
        .collect();

        own.finalize_source(&mut unrecognized, "duckdb.sources", &shared).await;

        let options = own
            .options
            .iter()
            .map(|(key, value)| (canonical_option_key(key), value.as_str()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            options,
            BTreeMap::from([
                ("aws_access_key_id".to_owned(), "own-id"),
                ("aws_region".to_owned(), "eu-west-1"),
                ("aws_secret_access_key".to_owned(), "own-key"),
            ])
        );
        assert!(own.aws_credentials.is_none());
    }

    #[cfg(feature = "unstable-duckdb")]
    #[tokio::test]
    async fn own_discovery_option_inherits_no_shared_key_pair() {
        let shared = prepared([
            ("access_key_id", json!("shared-id")),
            ("secret_access_key", json!("shared-key")),
        ]);
        let mut own = ObjectStoreConfig::default();
        let mut unrecognized =
            std::iter::once(("container_credentials_relative_uri", json!("/v2/credentials"))).collect();

        own.finalize_source(&mut unrecognized, "duckdb.sources", &shared).await;

        assert_eq!(
            own.options
                .keys()
                .map(|key| canonical_option_key(key))
                .collect::<Vec<_>>(),
            ["aws_container_credentials_relative_uri"]
        );
    }

    #[rstest]
    #[case::never_expires(None, 1)]
    #[case::expires_later(Some(Duration::from_secs(3600)), 1)]
    #[case::expires_within_margin(Some(Duration::from_secs(60)), 2)]
    #[tokio::test]
    async fn sdk_credentials_are_cached_until_near_expiry(#[case] lifetime: Option<Duration>, #[case] fetches: usize) {
        let (provider, calls) = counting_provider(lifetime);
        provider.get_credential().await.unwrap();
        let second = provider.get_credential().await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), fetches);
        assert_eq!(second.key_id, format!("id-{}", fetches - 1));
    }
}

/// Shared object-store HTTP client cache.
#[derive(Clone, Debug, Default)]
pub struct SharedHttpClients(pub(crate) Arc<DashMap<String, HttpClient>>);

impl HttpConnector for SharedHttpClients {
    fn connect(&self, options: &ClientOptions) -> object_store::Result<HttpClient> {
        let client = self
            .0
            .entry(format!("{options:?}"))
            .or_try_insert_with(|| ReqwestConnector::default().connect(options))?;
        Ok(client.clone())
    }
}

/// Credentials from an AWS SDK provider, cached until shortly before they expire.
///
/// The SDK's own chain does not cache (SDK clients do that in their identity cache), so
/// without this every request would re-run e.g. an STS `AssumeRole` or SSO lookup.
#[derive(Debug)]
pub struct AwsSdkCredentialProvider {
    provider: SharedCredentialsProvider,
    cached: tokio::sync::Mutex<Option<(Arc<AwsCredential>, Option<SystemTime>)>>,
}

impl AwsSdkCredentialProvider {
    /// How long before expiry cached credentials are replaced.
    const REFRESH_MARGIN: Duration = Duration::from_mins(5);

    fn new(provider: SharedCredentialsProvider) -> Self {
        Self {
            provider,
            cached: tokio::sync::Mutex::default(),
        }
    }
}

#[async_trait::async_trait]
impl CredentialProvider for AwsSdkCredentialProvider {
    type Credential = AwsCredential;

    async fn get_credential(&self) -> object_store::Result<Arc<Self::Credential>> {
        // Held across the fetch so concurrent callers wait for one refresh instead of each starting one.
        let mut cached = self.cached.lock().await;
        if let Some((credential, expiry)) = cached.as_ref()
            && expiry.is_none_or(|expiry| SystemTime::now() + Self::REFRESH_MARGIN < expiry)
        {
            return Ok(Arc::clone(credential));
        }
        let credentials = self
            .provider
            .provide_credentials()
            .await
            .map_err(|source| object_store::Error::Generic {
                store: "S3",
                source: Box::new(source),
            })?;
        let credential = Arc::new(AwsCredential {
            key_id: credentials.access_key_id().to_owned(),
            secret_key: credentials.secret_access_key().to_owned(),
            token: credentials.session_token().map(str::to_owned),
        });
        *cached = Some((Arc::clone(&credential), credentials.expiry()));
        Ok(credential)
    }
}

#[cfg(all(test, feature = "cog"))]
mod cog_tests {
    use object_store::ObjectStoreExt as _;
    use rstest::rstest;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::file::cog::CogConfig;
    use crate::config::file::{Config, ConfigurationLivecycleHooks as _};
    use crate::config::primitives::IdResolver;
    use crate::srv::RESERVED_KEYWORDS;

    #[tokio::test]
    async fn serialization_preserves_connection_options_and_redacts_credentials() {
        let mut config: CogConfig = serde_saphyr::from_str(
            "aws_endpoint: http://localhost:9000\naws_region: us-east-1\nallow_http: true\nskip_signature: false\naws_access_key_id: secret-id\nsecret_access_key: secret-key\ngoogle_bearer_token: secret-token\nazure_storage_sas_key: secret-sas\n",
        )
        .unwrap();
        config.finalize().await.unwrap();

        let value = serde_json::to_value(config).unwrap();
        insta::assert_json_snapshot!(value, @r#"
        {
          "allow_http": true,
          "aws_endpoint": "http://localhost:9000",
          "aws_region": "us-east-1",
          "skip_signature": false
        }
        "#);
    }

    #[tokio::test]
    async fn connection_options_survive_source_resolution() {
        let mut config: Config = serde_saphyr::from_str(
            "on_invalid: warn\ncog:\n  aws_endpoint: http://localhost:9000\n  allow_http: true\n  skip_signature: true\n  sources:\n    local: tests/fixtures/cog/usda_naip_128_none_z2.tif\n",
        )
        .unwrap();
        config.finalize().await.unwrap();
        let cog = &config.cog;
        assert_eq!(cog.custom.object_store.options["aws_endpoint"], "http://localhost:9000");

        let state = config.resolve(&IdResolver::new(RESERVED_KEYWORDS)).await.unwrap();
        let saved = serde_saphyr::to_string(&config.with_catalog(&state.tile_manager)).unwrap();
        let saved: serde_json::Value = serde_saphyr::from_str(&saved).unwrap();
        insta::assert_json_snapshot!(saved["cog"], @r#"
        {
          "allow_http": true,
          "aws_endpoint": "http://localhost:9000",
          "skip_signature": true
        }
        "#);
    }

    #[tokio::test]
    async fn generic_http_store_can_head_an_object() {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .and(path("/image.tif"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-length", "42")
                    .insert_header("etag", "\"fixture\""),
            )
            .mount(&server)
            .await;

        let mut cog = CogConfig::default();
        cog.unrecognized
            .insert("allow_http".to_owned(), serde_json::json!(true));
        cog.finalize().await.unwrap();
        let config = &cog.object_store;
        let url = url::Url::parse(&format!("{}/image.tif", server.uri())).unwrap();
        let (store, object_path) = config.parse_url_opts(&url).unwrap();
        let metadata = store.head(&object_path).await.unwrap();

        assert_eq!(metadata.size, 42);
        assert_eq!(metadata.e_tag.as_deref(), Some("\"fixture\""));
    }

    #[tokio::test]
    async fn headers_are_sent_only_for_the_source_that_sets_them() {
        let server = MockServer::start().await;
        for name in ["one", "two"] {
            Mock::given(method("HEAD"))
                .and(path(format!("/{name}.tif")))
                .and(header("Authorization", format!("Bearer {name}")))
                .respond_with(ResponseTemplate::new(200).insert_header("content-length", "42"))
                .mount(&server)
                .await;
        }

        let mut cog = CogConfig::default();
        cog.unrecognized
            .insert("allow_http".to_owned(), serde_json::json!(true));
        cog.finalize().await.unwrap();
        for (name, token, accepted) in [
            ("one", Some("Bearer one"), true),
            ("two", Some("Bearer two"), true),
            ("one", Some("Bearer two"), false),
            ("one", None, false),
        ] {
            let url = url::Url::parse(&format!("{}/{name}.tif", server.uri())).unwrap();
            let headers = token.map(|token| ("Authorization".to_owned(), token.to_owned()));
            let (store, object_path) = cog
                .object_store
                .parse_url_with_headers(&url, &headers.into_iter().collect())
                .unwrap();
            assert_eq!(store.head(&object_path).await.is_ok(), accepted, "{name} {token:?}");
        }
    }

    #[rstest]
    #[case::not_http("s3://bucket/image.tif", "Authorization", "Bearer secret")]
    #[case::bad_name("https://example.com/image.tif", "bad name", "secret")]
    #[case::bad_value("https://example.com/image.tif", "Authorization", "secret\n")]
    fn unusable_headers_are_refused_without_naming_their_value(
        #[case] url: &str,
        #[case] name: &str,
        #[case] value: &str,
    ) {
        let headers = [(name.to_owned(), value.to_owned())].into();
        let error = CogConfig::default()
            .object_store
            .parse_url_with_headers(&url::Url::parse(url).unwrap(), &headers)
            .unwrap_err()
            .to_string();
        assert!(error.contains("`headers`") && !error.contains("secret"), "{error}");
    }
}
