# Deploying `lobby-push` (stateless FCM wake-up relay)

`lobby-push` lets any self-hosted `lobby-server` wake up Android phones through Firebase Cloud
Messaging (FCM) without storing chat data, usernames or Lobby addresses. Every wake-up carries
only `{ token, lobbyInstanceId, kind, messageId }`, and the phone fetches the actual Message
directly from its own Lobby over HTTPS.

## 1. Create a Firebase project (one time)

1. In the Firebase Console, create a project and add an Android app with package name
   `io.github.frisksitron.lobby`.
2. Download `google-services.json` and place it at `mobile/androidApp/google-services.json`
   before building the Android release APK.
3. In **Project Settings -> Service Accounts**, click **Generate new private key** and save the
   JSON file on your VPS (e.g., `/srv/lobby-push/firebase-sa.json`, mode `0600`).

## 2. Run alongside `lobby-server`

Add a service to your VPS Compose file (or run it directly):

```yaml
services:
  lobby-push:
    build:
      context: .
      dockerfile: deploy/Dockerfile.push
    restart: unless-stopped
    ports:
      - "127.0.0.1:8090:8090"
    environment:
      LOBBY_PUSH_BIND: "0.0.0.0:8090"
      LOBBY_PUSH_CREDENTIALS_FILE: "/run/secrets/firebase-sa.json"
    volumes:
      - /srv/lobby-push/firebase-sa.json:/run/secrets/firebase-sa.json:ro
```

## 3. Reverse-proxy with Caddy

```caddyfile
push.late.fm {
    reverse_proxy 127.0.0.1:8090
}
```

Check health: `curl https://push.late.fm/health` -> `{"status":"ok"}`.
