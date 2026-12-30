# Show your Discord voice channel on the pill

Pilune reads your voice channel from the Discord app on the same PC. Discord allows this only for a registered app, so you create your own. It is free, takes a few minutes and needs no code. The same steps, with buttons and copy fields, are in Settings → Pill and panel → Shape and opening → Discord.

1. In the [Discord developer portal](https://discord.com/developers/applications), choose **New Application** and name it Pilune.
2. On **General Information**, copy the **Application ID** and paste it into Pilune.
3. On **OAuth2**, turn on **Public Client**.
4. On the same page, add `http://127.0.0.1` under **Redirects**, then save.
5. With Discord open, choose **Connect** in Pilune, then **Authorize** in the Discord window.

Pilune does not need the client secret. Do not paste it anywhere.

Discord lets only the owner of the app and the testers you invite sign in this way, so each person needs their own app. The web version of Discord does not offer this connection.

What Pilune reads and where it goes is in [PRIVACY.md](../PRIVACY.md).
