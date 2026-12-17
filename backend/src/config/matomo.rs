use crate::util::HttpUrl;


#[derive(Debug, confique::Config)]
pub(crate) struct MatomoConfig {
    /// URL of your Matomo server. Example: "https://matomo.myuni.edu/matomo/".
    ///
    /// Note: Adding the filename of the Matomo script to the URL configured here should result in
    /// a URL to a publicly accessible JS file.
    #[config(validate = HttpUrl::ensure_no_fragment, validate = HttpUrl::ensure_no_query)]
    pub(crate) server: Option<HttpUrl>,

    /// Matomo site ID, e.g. `side_id = "1"`
    pub(crate) site_id: Option<String>,

    /// Filename for the Matomo JS script.
    #[config(default = "matomo.js")]
    pub(crate) tracker_url_js: String,

    /// Filename for the Matomo PHP endpoint.
    #[config(default = "matomo.php")]
    pub(crate) tracker_url_php: String,

    /// Additional commands pushed to `_paq` when initializing the tracker.
    /// Each command is an array with the method name as first element,
    /// followed by its arguments. Example:
    ///
    /// ```
    /// setup_commands = [
    ///     ["enableLinkTracking"],
    ///     ["disableBrowserFeatureDetection"],
    ///     ["setCookieDomain", "*.myuni.edu"],
    /// ]
    /// ```
    #[config(default = [["enableLinkTracking"]], validate = validate_setup_commands)]
    pub(crate) setup_commands: Vec<Vec<serde_json::Value>>,

    /// Whether to track page views. If enabled, Tobira reports a page view on
    /// initial page load and on every navigation within Tobira.
    #[config(default = true)]
    pub(crate) track_page_views: bool,
}

impl MatomoConfig {
    /// Whether the frontend should report page views to Matomo.
    pub(crate) fn page_view_tracking_enabled(&self) -> bool {
        self.server.is_some() && self.site_id.is_some() && self.track_page_views
    }

    /// Returns the JS code for initializing the Matomo tracking or `None` if
    /// Matomo is not configured.
    pub(crate) fn js_code(&self) -> Option<String> {
        let (Some(server), Some(site_id)) = (&self.server, &self.site_id) else {
            return None;
        };

        let setup_commands = self.setup_commands.iter()
            .map(|cmd| format!("\n            _paq.push({});", serde_json::Value::from(cmd.clone())))
            .collect::<String>();

        let out = format!(r#"
            // Matomo tracking code
            var _paq = window._paq = window._paq || [];{setup_commands}
            (function() {{
              var u="{server}";
              _paq.push(['setTrackerUrl', u+'{php}']);
              _paq.push(['setSiteId', '{site_id}']);
              var d=document, g=d.createElement('script'), s=d.getElementsByTagName('script')[0];
              g.async=true; g.src=u+'{js}'; s.parentNode.insertBefore(g,s);
            }})();
        "#,
            php = self.tracker_url_php,
            js = self.tracker_url_js,
        );

        // Fix indentation, super duper important.
        Some(out.replace("\n            ", "\n      "))
    }
}

fn validate_setup_commands(commands: &Vec<Vec<serde_json::Value>>) -> Result<(), String> {
    for cmd in commands {
        if !cmd.first().is_some_and(|m| m.is_string()) {
            return Err(format!(
                "invalid command {}: first element must be the method name (a string)",
                serde_json::Value::from(cmd.clone()),
            ));
        }
    }
    Ok(())
}
