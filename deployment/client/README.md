# OTClient Redemption 4.2

Use a release from [OTClient Redemption](https://github.com/opentibiabr/otclient)
and select game protocol `1525`. Install the matching 15.25 assets using the
client's asset setup. A manual installation belongs under `data/things/1525/`
and uses the modern appearance and sprite catalog. The client reports missing
assets before login. Obtain the assets from a source you are entitled to use.

## The two HTTP endpoints

| Purpose | Local Compose URL | Account |
| --- | --- | --- |
| Enter the game | `http://127.0.0.1:8088/login` | Regular account |
| Watch a cast | `http://127.0.0.1:8080/login.php` | `@cast` with an empty password |

For either endpoint, enable **HTTP login**, use the full URL in the server
field and select protocol 1525. For a remote server, replace the loopback address
and make sure the world list advertises an address reachable from the client.
The world connection uses TCP 7172 by default.

To save both entries in `init.lua`:

```lua
Servers_init = {
    ["http://127.0.0.1:8088/login"] = {
        port = 8088, protocol = 1525, httpLogin = true,
    },
    ["http://127.0.0.1:8080/login.php"] = {
        port = 8080, protocol = 1525, httpLogin = true,
    },
}
```

## Watch a cast

Use the [cast-aware MyAAC endpoint](../web/README.md). Select a bot from the
character list to follow it and wake it if it is hibernating. For a human
broadcasting with `!livestream on`, connect as `@livestream`. To use the fork's
separate human `/cast on` command, enable `allowPlayerCast` on the server and
connect as `@cast`. The server controls whether a human cast appears.
