# Yoink Cookie Sync

This Chromium extension sends selected browser cookies to your Yoink instance. The bot can use those credentials for authenticated media requests.

Cookies can grant account access. Use this extension only with an instance and operator you trust.

## Install

1. Open `chrome://extensions` in Chrome, Chromium, or Edge.
2. Enable Developer mode.
3. Select Load unpacked.
4. Select this `browser-extension/` directory.

## Send cookies

1. Sign in to the required provider in this browser.
2. Open the extension popup.
3. Set Bot URL to your trusted instance's HTTPS origin, such as `https://yoink.example.com`.
4. Send `/cookie token` to your bot.
5. Paste the token into the popup.
6. Review the domains in the popup.
7. Select Send Cookies.

The token expires after ten minutes and permits one successful submission. Validation or authorization failure does not constitute successful consumption.

The extension reads cookies for the listed domains, including HttpOnly cookies. It sends the token and browser cookie records as JSON to `/api/v1/dl/cookies/submit`. The server validates the records and converts them to Netscape format.

## Domains

Defaults are `youtube.com`, `tiktok.com`, `instagram.com`, and `x.com`.

Enter a hostname without a scheme, port, or path. Select Add current site to add the active HTTP or HTTPS tab's exact hostname. A domain can match cookies on its subdomains.

## Security and limits

The popup requires an HTTPS origin before it reads cookies. Bot URL cannot include credentials, a non-root path, a query, or a fragment. The submission request does not follow redirects or include extra browser credentials.

Chromium grants the extension access across sites. The popup reads cookies for the listed domains only when you select Send Cookies.

The popup stores the Bot URL and domain list in browser sync storage. It does not persist the submission token.

Cookies expire or become invalid when a provider changes a session. Submission does not guarantee that a provider will accept a later download.

See [cookie contracts](../docs/features/downloads/cookies.md) for authorization, limits, and replacement behavior.
