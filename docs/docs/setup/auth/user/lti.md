---
sidebar_position: 4
---

# LTI 1.3

> ```toml
> auth.source = "tobira-session"
> [[auth.src.lti.platforms]]
> ...
> ```

:::caution Early version

LTI support is new and still limited: it only lets users open Tobira from within an LMS and logs them in.
See ["Limitations"](#limitations).
Its configuration will likely somewhat change in the near future.

:::


## How it works

Tobira can be registered as an LTI 1.3 *tool* in an LMS (the *platform*), e.g. Moodle.
A user who clicks on a Tobira link in the LMS is then logged into Tobira, without entering credentials again:

- The LMS sends the user to `/~lti/login`, and Tobira sends them right back to the LMS to be authenticated.
- The LMS sends the user to `/~lti/launch`, with a signed token containing information about the user and the course they came from.
- Tobira verifies that token and builds a Tobira user from that data (see ["Mapping"](#mapping)).
- Tobira creates a [session](./tobira-session) for that user and sends them to the [landing page](#landing-page).

This works alongside the normal login: the login button and everything it does is unaffected.
If the user was already logged into Tobira, that session is replaced by the new one.
User data is only determined on launch.


## Setup in Tobira

Add one entry per registration of Tobira in an LMS.
LTI is enabled as soon as there is one entry.

```toml
[auth]
source = "tobira-session"

[[auth.src.lti.platforms]]
issuer = "https://moodle.my-uni.edu"
client_id = "AbCd1234"
auth_login_url = "https://moodle.my-uni.edu/mod/lti/auth.php"
keyset_url = "https://moodle.my-uni.edu/mod/lti/certs.php"
enrich.opencast = "required"
mapping.username = 'lti.custom.username'
mapping.display_name = 'claims.name'
mapping.email = 'claims.?email'
mapping.user_role = 'opencast.user_role'
mapping.roles = 'opencast.roles'
```

The first four values are shown by your LMS after you registered Tobira there.
Different LMS call them differently:

| Field | Also labeled | Meaning |
| --- | --- | --- |
| `issuer` | Platform ID | Identifies the LMS. Has to match exactly. |
| `client_id` | | The ID the LMS assigned to Tobira. |
| `auth_login_url` | Authentication request URL | Where Tobira sends users to be authenticated. |
| `keyset_url` | Public keyset URL | Keys to verify the tokens of the LMS. |

There must not be two entries with the same `issuer` and `client_id`.

Your LMS also shows a "deployment ID".
Tobira does not need it: by default, launches from all deployments of a registration are accepted.
To only accept specific ones, add `deployment_ids = ["1", "2"]` to the entry.


## Setup in your LMS

Register Tobira as LTI 1.3 tool with these values:

- **Initiate login URL**: `https://tobira.my-uni.edu/~lti/login`
- **Redirection URI**: `https://tobira.my-uni.edu/~lti/launch`
- **Tool URL** (or "target link URI"): the Tobira page users should end up on, e.g. `https://tobira.my-uni.edu/` (see ["Landing page"](#landing-page)).
- **Launch container**: new window. Embedding Tobira in an iframe does not work.
- **Public key / keyset URL**: Tobira does not need one for what it currently supports.
  If your LMS insists on a value, use `https://tobira.my-uni.edu/.well-known/jwks.json`.


## Mapping

Each platform has its own `mapping` and (optionally) `enrich`.
Both work exactly like they do for OpenID Connect, so see [the mapping documentation there](./oidc#mapping).
That includes the warning about choosing the username!
Only the variables holding the data from the LMS are different:

- `claims`: all claims of the token sent by the LMS.
- `lti`: only the LTI specific claims, with the prefix `https://purl.imsglobal.org/spec/lti/claim/` removed from their names.
  So `lti.roles` is the same as `claims["https://purl.imsglobal.org/spec/lti/claim/roles"]`.
  Useful ones: `lti.roles`, `lti.context` (the course, e.g. `lti.context.id`) and `lti.custom` (custom parameters).

Moodle sends no usable username by default: add `username=$User.username` to the custom parameters of the tool and use `lti.custom.username` in your mapping.
To see what your LMS actually sends, see ["Debugging"](#debugging).

:::danger Custom parameters

In many LMS, custom parameters cannot only be set by the admin for the whole tool, but also by teachers for a single link.
Before using `lti.custom.*` for the username or for roles, make sure that teachers cannot set or override that parameter in your LMS.
Otherwise, they can log into Tobira as any user.

:::


## Landing page

After a successful launch, the user is sent to the "target link URI" of the launch, which in most LMS is the configured tool URL.
If that is not a page of this Tobira (or if it is one of the `/~lti/` routes), the user ends up on the home page.
In the future, there will be more flexibility regarding that.


## Debugging

To see all claims Tobira receives from your LMS, configure this log filter:

```toml
[log]
filters."tobira::auth" = "trace"
```

Note that the log then contains personal data of users.

If a launch fails, the user ends up on an error page.
The reason is logged by Tobira: launches from an LMS that is not configured and problems with your mapping as warning, a failed Opencast lookup as error, and most other things (e.g. invalid tokens or users unknown to Opencast) only with level "debug".
If Tobira logs nothing at all, the launch never reached it: check the URLs configured in your LMS.


## Limitations

- Tobira only works in a new window or tab, not embedded in an iframe.
- Only the basic launch is supported: no Deep Linking, no roster or grade services, no dynamic registration.
- All links of one registered tool lead to the same page, unless your LMS lets you change the target link URI per link.
- Changes in the LMS or in Opencast only take effect on the next launch.

Some of these limitations will be lifted in the future.
