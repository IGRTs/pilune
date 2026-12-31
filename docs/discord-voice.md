# Discord voice on the bar

Experimental and off by default. Only the application owner and invited testers can attempt sign-in. Registering an app does not guarantee Discord will grant restricted RPC access. Pilune needs the signed Discord desktop client in the same Windows session. The same steps, with buttons and copy fields, are in Settings → Pill and panel → Shape and opening → Discord.

1. In the [Discord developer portal](https://discord.com/developers/applications), choose **New Application** and name it Pilune.
2. On **General Information**, copy the **Application ID** and paste it into Pilune.
3. On **OAuth2**, turn on **Public Client**.
4. On the same page, add `http://127.0.0.1` under **Redirects**, then save.
5. With Discord open, choose **Connect** in Pilune, then **Authorize** in the Discord window.

Display requests `identify`, `rpc` and `rpc.voice.read`. Select **Allow voice controls** before connecting to request `rpc.voice.write` as well. Without write access the card only displays participants. Disconnect removes the local login and reports whether Discord confirmed revocation. Pilune does not need the client secret. Do not paste it anywhere.

When Discord is on, Pilune adds a **Discord** item at the end of the left side of the bar (unless you already placed it somewhere). It appears only while you are in a voice channel. Point at the avatars for controls, or click to keep the card open. You can drag the item to another slot or pull it off the bar. It then floats as a bubble that goes to the nearer side edge of the screen and grows with the people in the channel. Drag it back onto the bar or use **Put on the bar** in the card. Exclusive fullscreen games cover the floater. Dragging away from the bar still removes other widgets, but Discord floats instead.

Discord lets only the owner of the app and the testers you invite sign in this way, so each person needs their own app. The web version of Discord does not offer this connection.

What Pilune reads and where it goes is in [PRIVACY.md](../PRIVACY.md).
