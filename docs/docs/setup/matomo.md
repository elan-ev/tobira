---
sidebar_position: 11
---

# Matomo

To collect statistical data about Tobira usage, you can use [Matomo](https://matomo.org/).
If configured, Tobira loads the Matomo tracking code and reports page views.
Additionally, you can configure the Paella player to send player events.

## Privacy, GDPR and consent

Before collecting any data, you have to understand the legal situation of doing so.
There are two resources on this topic by Matomo:
- [Lawful basis for processing personal data under GDPR with Matomo](https://matomo.org/blog/2018/04/lawful-basis-for-processing-personal-data-under-gdpr-with-matomo/)
- [How to not process any personally identifiable information (PII) with Matomo, and what it means for you](https://matomo.org/blog/2018/04/how-to-not-process-any-personal-data-with-matomo-and-what-it-means-for-you/)

The best way to comply with the law is to make sure the data you collect is no "personal data"/"personally identifiable information".
Some relevant settings can be configured in Tobira via `setup_commands` (see below), e.g. `disableCookies`.
Others are configured in Matomo itself, e.g. IP anonymization or data retention.

If you must, you can instead comply with the law by asking for the user's consent.
Note however, that Tobira's `general.initial_consent` is not yet connected to Matomo.
While users cannot use Tobira before agreeing, the Matomo script is still loaded and the page view of the page they land on is still reported before they agree.


## Configuration

First, you have to tell Tobira about your Matomo server so that the correct tracking code can be loaded.

```toml
[matomo]
server = "https://matomo.my-university.edu/matomo/"
site_id = "1"
```

With that, Tobira tracks:
- **Page views**: on initial page load and on every navigation within Tobira.
  The `t` query parameter (video start time) is removed from reported URLs.
  You can disable this with `track_page_views = false`.
- **Outlinks and downloads**: clicks on links leaving Tobira or pointing to downloadable files (e.g. video downloads).
  This is Matomo's "link tracking", enabled via the default value of `setup_commands`.
  Video downloads are only tracked if `auth.auth_static_files` is disabled (it's enabled by default).

### Additional tracker settings

To configure the Matomo tracker further, you can specify `setup_commands`.
Each command is an array with the method name as the first element, followed by its arguments.
These are pushed to `_paq` before the Matomo script is loaded.
See [Matomo's JavaScript tracking API reference](https://developer.matomo.org/api-reference/tracking-javascript) for all available methods.

```toml
[matomo]
setup_commands = [
    ["enableLinkTracking"],
    ["disableCookies"],
    ["disableBrowserFeatureDetection"],
]
```

Setting `setup_commands` overrides the default value `[["enableLinkTracking"]]`, so you have to include it explicitly if you want to keep link tracking.
Only values expressible in TOML can be used as arguments, i.e. no JavaScript functions or `null`.


## Paella player events

In order to track events in the video player (e.g. play or pause), you have to configure Paella to send them.

```toml
[player]
paella_plugin_config = """{
    "es.upv.paella.userEventTracker": {
        "enabled": true,
        "context": "userTracking"
    },
    "es.upv.paella.matomo.userTrackingDataPlugin": {
        "enabled": true,
        "context": ["userTracking"],
        "matomoGlobalLoaded": true,
        "events": {
            "category": "PaellaPlayer",
            "action": "${event}",
            "name": "${videoId}"
        }
    }
}"""
```

See [the Paella docs](https://github.com/polimediaupv/paella-user-tracking?tab=readme-ov-file#matomo-user-tracking-data-plugin) for more information on configuring this.
Note though that `matomoGlobalLoaded` should be `true`.
