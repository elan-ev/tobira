---
sidebar_position: 3
---

# OpenID Connect

> ```toml
> auth.source = "tobira-session"
> auth.src.oidc.enabled = true
> ```

:::caution Early version

OpenID Connect (OIDC) support is new.
Its configuration will likely somewhat change in the near future.
The functionality will stay, but expect to adjust your configuration then.

:::


## How it works

Tobira can log users in via an OIDC identity provider (IdP).
It uses the *authorization code flow* (with PKCE):

- The user visits `/~oidc/login` (usually by clicking the login button) and is redirected to your IdP.
- After logging in there, the IdP redirects the user back to `/~oidc/callback`.
- Tobira fetches the ID token and the userinfo from the IdP, and builds a Tobira user from that data (see ["Mapping"](#mapping)).
- Tobira creates a [session](./tobira-session) for that user and sends them back to the page they came from.

User data is only determined at login.
Changes in your IdP (or in Opencast) only take effect the next time the user logs in.


## Setup in your identity provider

Register Tobira as a client:

- **Client type**: confidential, i.e. with a client secret.
  Tobira sends the secret in the body of the token request (`client_secret_post`).
- **Redirect URI**: `https://tobira.my-uni.edu/~oidc/callback`
- **Post logout redirect URI**: `https://tobira.my-uni.edu/` (see ["Logout"](#logout))
- **Flow**: authorization code. PKCE with `S256` is used.
- **Scopes**: by default, Tobira requests `openid profile email`. This can be changed via `auth.src.oidc.scope`.


## Setup in Tobira

```toml
[auth]
source = "tobira-session"
login_link = "/~oidc/login"

[auth.src.oidc]
enabled = true
issuer_url = "https://idp.my-uni.edu/realms/main"
client_id = "tobira"
client_secret = "..."

[auth.src.oidc.enrich]
opencast = "required"

[auth.src.oidc.mapping]
username = 'claims.preferred_username'
display_name = 'claims.name'
email = 'claims.?email'
user_role = 'opencast.user_role'
roles = 'opencast.roles'
```

A few notes:

- `login_link` has to be set like this for the login button to start the OIDC login.
  Otherwise, the button leads to Tobira's built-in login page.
- `issuer_url` has to be exactly what your IdP calls itself: the `issuer` value in its `/.well-known/openid-configuration`.
- All options are described in [the configuration reference](../../config), in the section `[auth.src.oidc]`.


## Mapping

OIDC only standardizes a few pieces of user information (called *claims*), and every IdP is configured differently.
So you have to tell Tobira how to build [the user information it needs](./#user-information-tobira-needs) from the claims your IdP provides.
This is done in `auth.src.oidc.mapping`, where each field is a [CEL](https://cel.dev) expression.
CEL is a small expression language: no statements, no loops, just one expression per field.

The variables available to the expressions, which fields are required, and how missing claims are handled is described in [the configuration reference](../../config).
To see what claims your IdP actually provides, see ["Debugging"](#debugging).

:::danger Choosing the username

- The `username` has to be identical to the username of that user in Opencast.
- It must never change: a user with a different username is a different user for Tobira.
  Changing the `username` expression later has the same effect for all your users.
- Use a claim that the user cannot change themselves.
  The examples on this page use `preferred_username`, which is the right claim for many setups, but only if users cannot change it themselves in your IdP.
  Check that! If they can, they could impersonate others.

:::


### Roles from Opencast

In the example above, Tobira asks Opencast what it knows about the user (`enrich.opencast`) and takes the roles from there.
That way, users have the same roles in Tobira as they have in Opencast, including the ones Opencast gets from an LMS, for example.

It is also an easy way to give specific users special permissions in Tobira:
create a user with the same username in Opencast and give it roles like `ROLE_TOBIRA_ADMIN`.

With `"required"`, users unknown to Opencast cannot log in.
With `"optional"` they can, but `opencast.roles` is empty and the other fields don't exist, which your expressions have to deal with:

```toml
[auth.src.oidc.enrich]
opencast = "optional"

[auth.src.oidc.mapping]
username = 'claims.preferred_username'
display_name = 'claims.name'
user_role = 'opencast.?user_role.orValue("ROLE_USER_" + username)'
roles = 'opencast.roles'
```

:::caution

Tobira asks Opencast about whatever username your `username` expression results in.
If that happens to be the username of a local Opencast account (e.g. `admin`), the user gets all roles of that account.
So make sure that no user can get your IdP to hand out such a username.

:::


### Roles from claims

You can also build roles from the claims, without asking Opencast.
Make sure that `user_role` is exactly the user role Opencast uses for that user.

```toml
[auth.src.oidc.mapping]
username = 'claims.preferred_username'
display_name = 'has(claims.name) ? claims.name : claims.given_name + " " + claims.family_name'
user_role = '"ROLE_USER_" + username'
roles = 'claims.?groups.orValue([]).map(g, "ROLE_GROUP_" + g)'
```


### Combining both

Lists can be concatenated with `+`, so that additional roles can be added based on conditions.

```toml
[auth.src.oidc.mapping]
username = 'claims.preferred_username'
display_name = 'claims.name'
user_role = 'opencast.user_role'
roles = '''
    opencast.roles
    + (username in ["anna", "bob"] ? ["ROLE_TOBIRA_ADMIN"] : [])
    + (claims.?affiliation.orValue([]).exists(a, a == "staff") ? ["ROLE_TOBIRA_UPLOAD"] : [])
'''
```

If your logic cannot be expressed like this (e.g. because you need to ask another system), you have to use [a callback](./callback) instead of Tobira's OIDC support for now.


## Logout

What happens when a user who logged in via OIDC clicks the logout button is configured via `auth.src.oidc.logout`:

- `"provider"` (default): Tobira deletes its session and then sends the user to your IdP to be logged out there as well.
  Afterwards, the IdP sends the user back to Tobira's home page.
  For that, the "post logout redirect URI" mentioned above has to be registered at your IdP.
  If your IdP does not support this kind of logout, users are only logged out of Tobira (and Tobira logs a warning about that).
- `"local"`: only the Tobira session is deleted.
  The user stays logged in at your IdP, so clicking "login" again likely logs them in without asking for credentials.

All of this is ignored if `auth.logout_link` is set: then Tobira deletes its session and sends the user to that link.
So you usually want to leave `auth.logout_link` unset.


## Debugging

To see all claims Tobira receives from your IdP, configure this log filter:

```toml
[log]
filters."tobira::auth" = "trace"
```

Note that the log then contains personal data of users logging in.

If a login fails, the user ends up on an error page.
The reason is logged by Tobira: problems with your mapping as warning, a failed Opencast lookup as error, and most other things (e.g. users unknown to Opencast or a failed token exchange with the IdP) only with level "debug".

Tobira caches the OpenID configuration of your IdP (its `/.well-known/openid-configuration`) for one hour.
So if you change something there, e.g. enable logout support in your IdP, restart Tobira or wait.
