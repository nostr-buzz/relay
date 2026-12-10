use super::http::{Reply, invalid};
use super::*;

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicProfile {
    name: Option<String>,
    description: Option<String>,
    contact: Option<String>,
    operator: Option<String>,
    icon: Option<String>,
    banner: Option<String>,
}

impl PublicProfile {
    pub(super) fn from_db(db: &Connection) -> Result<Self> {
        let stored: String =
            db.query_row("SELECT profile FROM settings WHERE id=1", [], |row| {
                row.get(0)
            })?;
        Ok(serde_json::from_str(&stored)?)
    }

    pub(super) fn validated(mut self) -> Reply<Self> {
        if self
            .name
            .as_ref()
            .is_some_and(|name| name.trim().is_empty() || name.len() > 120)
            || self
                .description
                .as_ref()
                .is_some_and(|description| description.len() > 4096)
            || self
                .contact
                .as_ref()
                .is_some_and(|contact| contact.len() > 300)
        {
            return Err(invalid());
        }
        if let Some(operator) = self.operator.as_mut() {
            *operator = pubkey(operator).map_err(|_| invalid())?;
        }
        for value in [self.icon.as_ref(), self.banner.as_ref()]
            .into_iter()
            .flatten()
        {
            let url = url::Url::parse(value).map_err(|_| invalid())?;
            if value.len() > 1024
                || url.scheme() != "https"
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(invalid());
            }
        }
        Ok(self)
    }

    pub(crate) fn apply(self, config: &mut crate::config::Config) {
        if let Some(name) = self.name {
            config.name = name;
        }
        if let Some(description) = self.description {
            config.description = description;
        }
        if let Some(contact) = self.contact {
            config.contact = Some(contact);
        }
        if let Some(operator) = self.operator {
            config.pubkey = Some(operator);
        }
        if let Some(icon) = self.icon {
            config.icon = crate::config::Image::Url(icon);
        }
        if let Some(banner) = self.banner {
            config.banner = crate::config::Image::Url(banner);
        }
    }
}
