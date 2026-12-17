# WhatsApp Business

Use Meta’s Cloud API with a WhatsApp Business Account, a registered business
phone number, and an access token with the `whatsapp_business_messaging`
permission. This connector does not pair with a personal WhatsApp account.

```sh
cargo run --locked --features whatsapp --example whatsapp
```

Set `WHATSAPP_ACCESS_TOKEN`, `WHATSAPP_APP_SECRET`, `WHATSAPP_VERIFY_TOKEN`,
`WHATSAPP_BUSINESS_ACCOUNT_ID`, `WHATSAPP_PHONE_NUMBER_ID`, and
`WHATSAPP_ALLOWED_SENDER` privately. The last value is the allowed contact’s
WhatsApp identity, not the business phone number. Use the contact’s business-scoped
user ID (BSUID) when Meta provides it; the connector prefers it over the
phone number. A numeric WhatsApp ID is supported when a BSUID is unavailable. Forward GET and POST on
`/whatsapp/webhook` to the example at `127.0.0.1:8788` through your trusted
HTTPS reverse proxy. Preserve the raw POST body and `X-Hub-Signature-256`
header; don't log webhook verification query strings. Configure the public
callback and the same verification token in Meta, and subscribe the app to
the account’s `messages` field.

The example only replies `pong` to `ping` from that contact. The webhook
receives incoming one-to-one text and sends contextual replies using Graph API
v26.0. It does not handle media, groups, delivery receipts, or approved templates. Meta restricts free-form
replies to the customer service window; the crate does not retry or fall back
to another recipient or message type. Use durable dedupe and queues in
production rather than the example's bounded in-memory ones.

See [WhatsApp Business Platform](https://developers.facebook.com/documentation/business-messaging/whatsapp/overview)
[business-scoped user IDs](https://developers.facebook.com/documentation/business-messaging/whatsapp/business-scoped-user-ids),
and [Meta Webhooks](https://developers.facebook.com/docs/graph-api/webhooks/getting-started/).
