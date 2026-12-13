# December 13 usage-accounting audit

The [remaining accounting audit](https://github.com/burin-labs/harn/issues/7320)
expired on December 11 with five providers still unverified. This review
renews the queue through January 10 and leaves every accounting declaration
and verified evidence entry in place. No new wire observation ran in this
cycle, so no provider leaves the queue.

- `cloudflare_ai_gateway` and `local` report whatever the configured upstream
  reports. A universal declaration needs a contract that keeps the upstream
  distinction; one account's observation would not establish it.
- `cohere`: the compatibility API documents streamed text but not the final
  usage frame or the cache-counter contract, as recorded in the
  [November 27 audit](2026-11-27-usage-accounting.md).
- `parasail` and `siliconflow`: no credential is available for an exact-route
  probe, and the published schemas do not establish terminal streaming usage
  or cache emission. Schema silence is not evidence of `false`.

The next proof is unchanged: exact-route cache accounting and final streaming
receipts, each with a missing-counter versus measured-zero control.
