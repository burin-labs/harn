# LLM providers

## Built-in providers

Harn includes adapters for common cloud providers and local OpenAI-compatible
servers. The model catalog is the current source of truth:

```bash
harn models list
harn models list --provider anthropic
harn models info <model>
```

### Inference admission preview

`harn provider admission --request '<JSON>'` checks the configured endpoint,
then returns a policy decision for a concrete provider and model without
contacting the provider. For example:

```bash
harn provider admission --request '{"provider":"ollama","model":"selected-model","boundary":{"reach":"local_only","allow_training_discounts":false}}'
```

The request accepts `provider`, `model`, an optional `boundary`, and optional
`data_controls`. The boundary meets the process and inherited inference
ceilings; it cannot widen them. Data controls use the selected chat transport's
actual control plan under default API routing, including models that require
Responses. Live preflight also checks an explicitly selected API mode.

Read the required `status` field: `admitted`, `denied`, or `unknown`. A valid
snapshot exits successfully for all three decisions. Missing catalog facts or
malformed host authority remain `unknown`. The snapshot contains rule names and
route facts, never credentials, endpoint URLs, or request-control values.
`training_control_planned` describes a control the transport can apply. The
preview does not apply it or establish model readiness. Inference enforces its
boundary again at dispatch.

A malformed configured endpoint exits unsuccessfully and returns a JSON
`configuration_error`: `invalid_url` or `not_absolute_http`. These diagnostics
contain no endpoint or credential values. A valid destination without trusted
privacy facts still returns its actual admission decision. Native transports
validate their unchanged catalog endpoint templates when resolving platform
configuration; this check doesn't establish credentials or endpoint readiness.

When a host sets an inference ceiling, privacy and model facts come from the
host and verified catalog. Project `[llm]` overrides can restrict a route but
cannot create a no-training promise, a privacy control, or an open-weight
classification. Redirecting a provider to an endpoint without a matching
trusted declaration or remapping a model to a different wire identity makes
its hosted privacy facts unknown.
With a ceiling in effect, `provider_overrides.model` cannot replace the model
selected for admission, and OpenRouter model fallback lists cannot delegate to
unadmitted models. Inference requests do not follow HTTP redirects while a
ceiling is active, because the redirect destination was not admitted. Select
the intended model through the normal route.

`data_posture` is the data posture inference will send on this route: the
request's `data_controls` when given, otherwise the catalog's
`[data_controls_policy] default_posture`, and `default` on a transport that
cannot carry per-request controls. The per-request receipt reports the same
value as `requested_posture`. `data_controls_outcome` is what that posture does
on the route, and `data_controls_note` is the route's own handling note when its
model row declares one, otherwise its provider's. A route the catalog records as
training on API traffic with no control to stop it is `denied` under
`strictest_available`, with governing rule `data_controls.training_refused`
and the typed `data_controls_refusal: training_without_control`, because
inference refuses it before sending. Hosts read the typed field.

Embedders gating startup call `harn_vm::llm::api::preflight_inference_admission`.
It returns a snapshot or a typed `ProviderEndpointConfigurationError` before
privacy admission. It uses the active session's endpoint resolution, including
project, environment and host overrides. The policy-only
`preview_inference_admission` remains available when configuration validation
is handled separately. Request, snapshot and diagnostic schemas and host
records are generated from their owning types in the published protocol artifacts.

Set the provider credential in the environment. The complete list of providers
and the variables each one reads is in
[credential variables](../provider-support.md#credential-variables), generated
from this catalog. Two local providers take a location instead of a key:
`OLLAMA_HOST` for Ollama and `LOCAL_LLM_BASE_URL` for an OpenAI-compatible
server.

Do not rely on an implicit model in an example. Select a current model from the
catalog and set it explicitly in a call. See [Configure a model
provider](../provider-setup.md) for the short setup path, and the [provider
capability matrix](../provider-matrix.md) for per-model support.

Baseten Model APIs use `https://inference.baseten.co/v1`. The built-in catalog
includes current Baseten rows for GLM 5.2, Kimi K2.7 Code, DeepSeek V4 Pro,
GPT-OSS 120B, Nemotron, and prior GLM/Kimi routes, keyed as
`baseten/<provider>/<model>` so they can be compared with the same weights on
other hosts. Harn pins `baseten-glm-5.2` to text-format tools because live
native-tool probes returned GLM XML in assistant content instead of an OpenAI
`tool_calls` array; the Kimi, DeepSeek, GPT-OSS, and Nemotron Baseten aliases
pin native tools.

Ollama runs locally and doesn't require an API key. The default host is
`http://localhost:11434`.

### Meta Muse models

Muse Spark Open is the open-weight release; `muse-spark-1.3` selects Meta's
proprietary API model. Use `meta/muse-spark-open` through OpenRouter or select
a provider-qualified route from `harn models list`. The catalog also includes
Together, Fireworks, Hugging Face Router, Baseten, Groq, and Vercel routes.
Their context limits, prices, and account access differ.

Groq's route requires organization acceptance of the model's terms and access
to its limited preview. Baseten's route has no
live verification with Harn's probe account. Both retain unknown availability;
neither advertises verified native tool support. OpenRouter also serves the
model through Nebius. A partner announcement doesn't establish a direct model
ID or access for your account.

The [October catalog evidence](https://github.com/burin-labs/harn/blob/main/docs/llm/provider-evidence/2026-10-15-catalog-refresh.md)
records live tool and vision checks, account restrictions, and unverified routes.

Muse Wonder uses `muse-wonder-1.0` on Meta's API, `meta/muse-wonder` through
OpenRouter, and `vercel/meta/muse-wonder-1.0` on Vercel. Wonder Full is available
through Muse Code subscriptions and has no public API route. Meta's discounted
Spark contributor routes permit training on your traffic; Wonder has no
contributor API tier. See [Meta's rate card](https://dev.meta.ai/docs/pricing-rate-limits).

Modal's shared endpoints use a workspace-specific hostname as the request's
model ID. Configure an OpenAI-compatible provider overlay with the base URL
`https://inference.us-west.modal.direct/v1`, bearer authentication, and a
credential environment variable such as `MODAL_PROXY_TOKEN`. Set `wire_model`
to the hostname Modal shows for your endpoint. Harn doesn't invent a global
Modal model ID. See [Modal's endpoint integrations](https://modal.com/docs/guide/endpoint-integrations).

### Gemini 4 Argon

`gemini-4-argon` uses Google's Interactions API. Input, thinking, and output
share one context window. Harn supports the `low`, `medium`, and `high` thinking
levels and omits unsupported sampling controls. Explicit cache creation isn't
supported; implicit caching applies to eligible prefixes.

The direct route's introductory pricing ends November 30, 2026. Its catalog
promotion restores the published regular rates on December 1. Gateway routes
have separate rate cards. See [Google's migration reference](https://ai.google.dev/gemini-api/docs/latest-model).

Run `harn quickstart` to discover local Ollama models and create provider
configuration. To configure a local route without prompts, use
`harn quickstart --non-interactive --provider ollama --model <model>`.
See [Configure a model provider](../provider-setup.md) for configuration paths
and credential setup. Execution uses the selected route; setup is explicit.

For a generic OpenAI-compatible local server, set `LOCAL_LLM_BASE_URL` to
something like `http://192.0.2.10:8000` and either pass
`{provider: "local", model: "qwen2.5-coder-32b"}` or set
`LOCAL_LLM_MODEL=qwen2.5-coder-32b`.

For llama.cpp / `llama-server`, Harn has a separate `llamacpp` provider so Qwen
thinking-template quirks can be modeled independently from other local
OpenAI-compatible servers. Set `LLAMACPP_BASE_URL` when it is not listening on
`http://127.0.0.1:8001`. `harn models install local-qwen3.6-gguf` prints the
recommended Qwen3.6 GGUF download. Use `harn local launch local-qwen3.6
--provider llamacpp --model-source <path-to-gguf>` to start a Harn-managed
server, record its PID/log, verify readiness, and make `harn local stop`
responsible for cleanup.

For an Apple Silicon MLX OpenAI-compatible server, Harn uses
`MLX_BASE_URL` with a default of `http://127.0.0.1:8002`. Run
`harn provider ready mlx --model mlx-qwen3.6` to probe `/v1/models`
and verify that the configured model or alias is currently served. `harn local
launch mlx-qwen3.6 --provider mlx --model-source <mlx-path-or-hf-repo>`
uses the catalog's MLX launch shape (`mlx_lm.server`, host, port, readiness)
and stores a tracked PID for `harn local stop`.

### `harn local` runtime lifecycle

For interactive local-model setups, `harn local` unifies the per-provider
CLIs (`ollama`, `llama-server`, `mlx_lm.server`) under one surface:

```bash
# Survey every local provider, with served models and loaded-model
# memory footprint (Ollama /api/ps).
harn local list

# Active selection + machine profile defaults derived from RAM/GPU.
harn local status

# Bring up a model through the provider's cataloged lifecycle:
# Ollama warms the daemon; llama.cpp/MLX launch a tracked process.
harn local launch devstral-small-2:24b --provider ollama
harn local launch local-qwen3.6 --provider llamacpp --model-source ~/models/qwen3.6/Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf --ctx 8192
harn local launch local-qwen3.6 --provider llamacpp --model-source ~/models/qwen3.6/Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf \
  --ctx 65536 --gpu-layers all --parallel 1 --flash-attn on --jinja \
  --reasoning-format deepseek --chat-template-kwargs '{"enable_thinking":false}' \
  --cache-type-k q8_0 --cache-type-v q8_0
harn local launch mlx-qwen3.6 --provider mlx --model-source unsloth/Qwen3.6-35B-A3B-UD-MLX-4bit
harn local launch local-gemma4-e4b --provider vllm \
  --model-source google/gemma-4-e4b-it --lora-adapter tools=org/tools-lora

# Warm a model on its provider, evict conflicting local runtimes
# (drains Ollama's loaded set, stops tracked llama.cpp/MLX PIDs), and
# persist the selection to <state>/local/selection.json.
harn local switch qwen36-coder --ctx 65536 --keep-alive 1h

# Explain whether a model/runtime route is preferred, experimental, or
# quarantined on this machine profile.
harn local profile local-qwen3.6 --provider llamacpp --json

# Unload via keep_alive=0 (Ollama) or SIGTERM tracked PIDs.
harn local stop --all
```

For Harn-launched processes, a failed SIGTERM leaves the PID record intact so
the stop can be retried. A record is cleared only after SIGTERM succeeds or the
operating system reports that the tracked process has already exited.

`--ctx` / `--keep-alive` default to a machine profile derived from
RAM and accelerator presence — a 48 GB Apple Silicon laptop picks a
wider context window than a low-RAM Linux box. Override either by
passing the flag explicitly. State lives under
`<state_root>/local/` (`HARN_STATE_DIR` honored).

Model-specific local memory hints live under
`[models.<id>.local_memory]`. Harn treats them as conservative launch
guardrails: base resident GiB plus an approximate KV-cache GiB-per-1K-context
term, scaled by cache type and a safety margin. `harn local launch` uses those
facts to block obviously risky starts before spawning a process, recommends a
smaller `--ctx` when it can, and includes the `memory_plan` in `--json` output.
Pass `--allow-memory-risk` only when you have manually freed RAM or know the
catalog estimate is too conservative for your runtime build.

Managed-process launch flags are catalog-mapped, so the same Harn local launch
surface can express runtime-specific model and server settings without shell
wrappers. The llama.cpp mapping covers context, slots, GPU layers, K/V cache
types, Jinja, reasoning, flash attention, metrics, and JSON chat-template
kwargs. Use repeatable `--server-arg <token>` only for a flag that the runtime
catalog does not yet model; those tokens are appended verbatim and retained in
the PID receipt for reproducibility.

Local runtime launch mechanics live in the provider catalog under
`[providers.<id>.local_runtime]`, not in CLI-only code. The bundled rows cover
Ollama's daemon API, llama.cpp's `llama-server`, MLX-LM's `mlx_lm.server`, and
vLLM's `vllm serve`; user or project provider overlays can change command names,
default ports, arg names, prefix args, model-source environment variables, and
LoRA flag names for local runtime versions or platform-specific installs.

For vLLM cache accounting, start the server with
[`--enable-prompt-tokens-details`](https://github.com/vllm-project/vllm/blob/main/vllm/entrypoints/serve/utils/api_utils.py).
That option exposes `usage.prompt_tokens_details.cached_tokens`. Without it,
the server omits the counter; an absent counter does not establish a cache miss.

Dynamic runtimes such as vLLM and TGI deliberately do not ship a guessed model
row. Declare the concrete request model in the project manifest's `[llm]` table
or a user `providers.toml` overlay. Catalog export, dispatch audit, and
tool-scorecard planning then consume that row through the normal catalog path:

```toml
[llm.models."runtime/qwen"]
name = "Runtime Qwen"
provider = "vllm"
wire_model = "qwen-runtime"
context_window = 32768
```

For example, `harn provider tool-scorecard --plan-from-catalog
--route vllm:qwen-runtime --json` plans the configured route without contacting
the runtime. Until a concrete model row is configured, the plan reports vLLM or
TGI as `requires_runtime_model`.

Each local-runtime row declares a closed `kind`, `wire_protocol`, and `stop`
contract. Harn validates that ownership, request shape, and cleanup strategy are
coherent before the CLI can launch, inspect, warm, or evict the runtime.

For runtime rows that declare LoRA launch flags, `harn local launch` accepts
repeatable `--lora-adapter NAME=PATH_OR_REPO` values and forwards them through
the cataloged runtime shape. Use `harn models lora inspect --base <model>
<adapter> --provider <provider>` to check local PEFT adapter metadata and print
the corresponding Harn-managed launch command before starting the server. If
the adapter config declares a rank and the provider catalog has a max-rank
runtime flag, the generated command includes `--max-lora-rank` as well. Runtime
rows can also declare `lora_modules_value_format = "json_with_base_model"` for
servers such as vLLM whose LoRA module flag should carry parent-model lineage
metadata; Harn still exposes the portable `--lora-adapter NAME=PATH_OR_REPO`
CLI and keeps the provider-specific value shape in the catalog.
Use `harn models lora plan --base <model> --provider <provider>
--tool-format auto --corpus <path>` before training a new adapter. It resolves
the same provider capability matrix as runtime calls, records the effective
tool-call format, and prints a portable LoRA/QLoRA training, validation, eval,
inspect, and launch recipe without assuming a local GPU or machine-specific
paths. `--teacher <model>` adds a corpus refresh/distillation plan with
provenance manifest fields, hard-negative slices, and holdout gates; it does not
start training or inference. The plan also reports the template convention to
train against: native Gemma 4 or FunctionGemma tool templates stay distinct from
Harn text/json `<tool_call>` adapters, and the trainer contract calls out
assistant-only loss masks plus `messages`/`tools` columns, so train and serving
do not silently cross tool-call contracts. Omitting `--trainer` uses the neutral
`external_sft_trainer` contract; `--trainer trl_sft_trainer`,
`--trainer unsloth_sft`, and `--trainer external_sft_trainer` select
backend-specific contract notes without moving export, manifests, eval, or
promotion policy out of Harn. The JSON report exposes the machine-readable
training contract under `training.contract`, and
`training.target_modules` records the method-specific adapter target: QLoRA uses
PEFT's `all-linear` shorthand, while full LoRA keeps explicit attention
projection modules. Plan, manifest, and inspect JSON also expose
`serving.serving_requirements`, a structured serving contract for parser
ownership, provider flags, chat-template ids, required manifest metadata, and
promotion gates that cannot safely live only in operator notes. The
`corpus_refresh.model_aware_selection` block adds the
data-selection contract: score candidate examples by target-base failure bucket,
parser/schema difficulty, and turn-repair state; sample medium-difficulty
failures; keep holdouts frozen; and stop refresh rounds when they stop clearing
new buckets or regress no-write/non-tool behavior. The
`harn models lora export` command carries the same contract into dataset rows
and manifests with a stable contract id derived from the base model, provider,
effective tool format, dataset format, chat template, and tool-catalog policy,
plus
`contract.training_contract` fields for assistant mask, packing, parser
ownership, split policy, and required row metadata. Exported rows always carry
the source record/transcript ids, teacher route, target base/tool format,
split, license, deterministic tool-schema hash, and deterministic prompt
template hash. Source metadata wins when it declares those fields; otherwise
`--default-split` and `--default-license` provide portable defaults. The export
manifest repeats the required metadata list and defaults, so external trainers
can prove that a PEFT/QLoRA run used the same frozen cases, schemas, prompt
template, and Harn tool-call contract that promotion evals will probe. The
preflight and export surfaces also fail closed unless declared
`behavior_class` / `behavior_classes` metadata covers valid tool calls,
parallel tool calls, no-tool answers, unavailable-tool repair, and multi-turn
continuation, so adapter datasets cannot silently collapse to overcalling-only
positive examples. Preflight alone offers
`--behavior-strata-policy legacy-unclassified` for auditing a corpus where no
trainable record has behavior metadata. It reports `legacy_unclassified`,
keeps all five classes missing, and lists the record ids to review; partial
coverage remains `incomplete`, and export remains strict.

For the v0.10.18 to v0.10.19 upgrade, audit an existing corpus without
manufacturing coverage:

```bash
CORPUS=./lora-corpus/burin-tool-calling-corpus.jsonl
REPORT=./lora-corpus/v0.10.19-behavior-audit.json
harn models lora preflight --base local-gemma4-e4b --provider vllm \
  --corpus "$CORPUS" --behavior-strata-policy legacy-unclassified \
  --check --json > "$REPORT"
jq -r '.data.stats.behavior_strata.unclassified_record_ids[]' "$REPORT"
```

Review each reported source record, then tag only behavior it genuinely
demonstrates. The accepted canonical classes are `valid_tool_call`,
`parallel_tool_call`, `no_tool_answer`, `unavailable_tool_repair`, and
`multi_turn_continuation`; one record may use `behavior_classes` for multiple
real classes.

```bash
jq -c --arg id 'REAL_RECORD_ID' \
  'select((.id // "") == $id)' "$CORPUS"
cp "$CORPUS" ./lora-corpus/burin-tool-calling-corpus.v0.10.19.jsonl
${EDITOR:-vi} ./lora-corpus/burin-tool-calling-corpus.v0.10.19.jsonl
```

Return to strict mode and prove the trainer-emitted dataset covers every
class:

```bash
TAGGED=./lora-corpus/burin-tool-calling-corpus.v0.10.19.jsonl
harn models lora preflight --base local-gemma4-e4b --provider vllm \
  --corpus "$TAGGED" --behavior-strata-policy strict --check --json
harn models lora export --base local-gemma4-e4b --provider vllm \
  --tool-format native --corpus "$TAGGED" --check --json
```

The migration policy never infers a class or changes export behavior. The
default tool-catalog policy is `full_schema`; fixed-catalog compression
experiments must opt into `compressed_names` or `fixed_catalog_internalized` and
record `--tool-catalog-id` or `--tool-catalog-hash`, which becomes part of the
adapter contract and downstream receipts.
The promotion recipe carries `evaluation.evidence_contract`, which names the
preflight/export/manifest/inspect/tool-probe/base-eval/adapter-eval receipts
required for promotion plus optional `harn models batch` receipts for
latency-tolerant eval or corpus-refresh sweeps. The
plan's `launch` block also emits `harn models lora train` and post-training
`harn models lora manifest` commands. The train command is deterministic unless
`--execute` is supplied: it records caller-supplied backend argv, marks
`backend.argv_required` when dry-runs omit argv, captures trainer version and
input hashes, records Harn-derived serving metadata and structural dataset audit
counters, and emits the exact manifest/inspect commands to run after fitting.
Treat the train receipt plus manifest as the handoff from any external trainer
back into Harn; the same block includes a
`harn provider tool-probe` command for validating the served adapter route before
promotion evals.

The generated `serving_concurrency_probe` command selects a checked-in
tool-call case and runs the manifest's minimum trial count concurrently. Before
running the adapter-route command, replace `ADAPTER_PATH` with the inspected
adapter artifact path; Harn computes and records its deterministic digest. Its
`summary.json` records the requested and server-reported models, adapter
identity, parser lane, distinct provider request ids, concurrency, and explicit
usage/cost knownness. `harn models lora promote --check` rejects the receipt
when any model falls back, request ids collide, the artifact digest changes,
the parser contract fails, or adapter-binding evidence is missing. The base
route runs the same concurrent case without claiming an adapter identity.

Harn maintains local runtime risk profiles for hybrid-cache families
(Qwen3.6, Gemma4). The profile table records preferred runtimes,
required probes, known cache/parser risks, and workarounds for Ollama,
llama.cpp, and MLX. `harn local switch` refuses experimental or quarantined combinations
unless the required probes are supplied with `--probe-result` /
`--passed-probe` or the user passes `--force`.

Use the one-tool conformance probe to produce the JSON receipt consumed by
local lifecycle gates and eval harnesses:

```bash
harn provider tool-probe ollama --model devstral-small-2 --mode both --json
harn provider tool-probe dashscope --model qwen3.6-35b-a3b --mode non-streaming --repeat 5 --json
harn provider tool-probe ollama --model qwen3:8b --tool-format text --json
harn local switch ollama-gemma4 --probe-result gemma4-tool-probe.json
```

The report classifies each mode as a structured native tool call, parseable
Harn text tool call, raw model-specific tag, prose-only response, malformed
arguments, empty response, HTTP error, or transport error. Its
`tool_calling.fallback_mode` is the machine-readable choice downstream
systems should record: `native`, `text`, or `disabled`. Use `--repeat` for
provider reliability measurements; repeated summaries only pass when every
attempt for that mode succeeds. Probe requests preserve route generation
defaults and reserve visible-output headroom after the resolved reasoning
allowance, so a reasoning model is not scored as silent merely because hidden
reasoning exhausted a small generic completion budget.

For route selection rather than a one-off lifecycle receipt, run
`harn provider tool-calibrate --route provider:model`. It measures the fixed
case battery under native, fenced-JSON, and tagged-text emission and writes a
versioned snapshot. Point `HARN_TOOL_FORMAT_FITNESS_PATH` at a reviewed snapshot
before an eval starts; the runtime pins it on first use and never switches
formats midway through the process.

### Enterprise providers

Bedrock uses the AWS SDK credential chain, including environment credentials,
shared profiles (assume-role, SSO, and `credential_process`), web identity,
container credentials, and EC2 instance profile credentials. Set `AWS_REGION`,
`AWS_DEFAULT_REGION`, or `BEDROCK_REGION`. The model is a Bedrock model ID such
as `anthropic.claude-3-5-sonnet-20240620-v1:0` or
`meta.llama3-70b-instruct-v1:0`.

The SDK reads the session's captured launcher environment, including profile
selection, container authorization, region settings, and ordinary inputs needed
by profile credential helpers. Concurrent sessions keep separate captures;
changing process variables after launch does not change a session's SDK inputs.
Embedders supply a `LauncherEnvironment` through
`AcpServerConfig::with_launcher_environment` before starting the server. This
capture is an in-memory host input, never a credential-bearing ACP JSON field.
Granted sessions retain their static credential restriction and do not run SDK
discovery. A nonempty `AWS_SESSION_TOKEN` takes precedence over the declared
legacy `AWS_SECURITY_TOKEN`; empty tokens are absent.

Azure OpenAI requires `AZURE_OPENAI_ENDPOINT`, for example
`https://my-resource.openai.azure.com`. Harn routes the request to
`/openai/deployments/{deployment}/chat/completions` and uses the Harn
`model` value as the deployment name unless `AZURE_OPENAI_DEPLOYMENT` is
set. `AZURE_OPENAI_API_VERSION` defaults to `2024-10-21`. Authentication
uses `AZURE_OPENAI_API_KEY` via the `api-key` header, or
`AZURE_OPENAI_AD_TOKEN` / `AZURE_OPENAI_BEARER_TOKEN` as a bearer token.

Vertex AI requires a project and location. Set `VERTEX_AI_PROJECT` or
`GOOGLE_CLOUD_PROJECT`; set `VERTEX_AI_LOCATION` when the default
`us-central1` is not correct. Authentication uses
`VERTEX_AI_ACCESS_TOKEN` / `GOOGLE_OAUTH_ACCESS_TOKEN`, or a service-account
JSON file through `GOOGLE_APPLICATION_CREDENTIALS`. Harn exchanges service
account keys for a short-lived OAuth token with the cloud-platform scope.

The native Gemini API uses Google's `generateContent` shape directly. Harn
lowers native tools to `functionDeclarations`, records model-emitted
`functionCall` parts, returns tool observations as `functionResponse` parts,
and preserves Gemini thought signatures in conversation history without
showing those opaque bytes as visible reasoning. `harness.llm.call(..., {schema: ...})`
uses Gemini's JSON response controls (`responseMimeType` plus JSON schema),
and response usage maps `cachedContentTokenCount` to Harn's cache-read token
field.

Vertex AI also serves Gemini models through `generateContent`, but it is a
Google Cloud route with OAuth/service-account authentication and project /
location scoping. The built-in Vertex adapter shares the Google function
declaration schema for native tool definitions while keeping its existing
Google Cloud request envelope. OpenAI-compatible routes that serve Gemini
model IDs, such as OpenRouter or a local proxy, remain OpenAI-wire routes:
they use OpenAI-style `tool_calls` / `tools` and OpenAI-style structured-output
parameters rather than Gemini `functionCall`, `functionResponse`, or
`responseJsonSchema` parts.

#### Gemini Interactions API

Google serves the Gemini models over two synchronous endpoints, and Harn models
that as a second capability axis rather than as a model-name guess.
`message_wire_format = "gemini"` says the route is a Gemini route;
`live_endpoint_family` says which endpoint it dispatches to:

| `live_endpoint_family` | Endpoint | Notes |
| --- | --- | --- |
| `gemini_generate_content` (default) | `POST /v1beta/models/{model}:generateContent` | The legacy path. Everything above applies. |
| `gemini_interactions` | `POST /v1beta/interactions` | Google's recommended path for new projects (GA June 2026). |

Batch is a separate axis again: Gemini Batch accepts `generateContent`-shaped
bodies only, so a route on `gemini_interactions` still submits batches with
`batch_wire_format = "gemini"` at the published 50% discount. Vertex AI is
unaffected either way — it owns its own Google Cloud request envelope and always
delegates to the `generateContent` body builder.

Interactions models a turn as an ordered list of typed *steps* —
`user_input`, `thought`, `model_output`, `function_call`, `function_result` —
instead of `contents[].parts[]`. Harn projects both onto the same transcript
blocks, so scripts and tools see one contract. What the Interactions family adds:

- **Provider-side conversation state.** `previous_response_id` chains from the
  previous interaction rather than replaying history, so a chained turn sends
  only the new user input or tool results. Read the handle back from
  `result.telemetry.request_id`.
- **Streaming.** Text arrives as `step.delta` events and tool arguments arrive
  as a JSON object split across frames; `generateContent` has no streaming path
  in Harn.
- **Background execution.** `background: true` returns an in-progress
  interaction instead of blocking.

Three departures are worth knowing before you switch a route over:

- **Storage is opt-in.** The provider default is to retain the interaction;
  Harn sends `store: false` unless you set `store` explicitly or chain from a
  `previous_response_id`, because Harn owns transcripts. Chaining requires
  storage, so passing `previous_response_id` implies `store: true`.
- **Thinking is a four-rung ladder, not a budget.** `generation_config`
  takes `thinking_level` (`minimal` / `low` / `medium` / `high`) and has no
  "off" rung, so `thinking: {mode: "disabled"}` becomes `minimal`. A
  `budget_tokens` request has no representation and is dropped — the dry-run
  request audit reports the omission.
- **Fewer sampling knobs.** `frequency_penalty`, `presence_penalty`, and a
  named `tool_choice` pin have no Interactions field. A named tool choice
  narrows to "must call some tool"; the penalties are reported as omitted.

Selecting the family is a capability override in `harn.toml`. `extends = true`
makes it a one-field overlay; without it the row *replaces* the shipped
capability row and takes the thinking budgets and media flags with it:

```toml
[[capabilities.provider.gemini]]
model_match = "gemini-3.5*"
extends = true
live_endpoint_family = "gemini_interactions"
```

Not every model is served by both endpoints — Google rolls newer Gemini models
onto Interactions — so check the route before switching it. The
`provider_capabilities` builtin returns the resolved `live_endpoint_family` and
honors project overrides:

```harn
const caps = harness.llm.provider_capabilities(
  "gemini", "gemini-3.5-flash",
)
// gemini_interactions
harness.stdio.println(to_string(caps.live_endpoint_family ?? "nil"))
```

`harn provider dispatch-explain gemini <model>` also prints `live_endpoint`, but
it is a built-in-registry lookup and does not read project capability
overrides.

### OpenAI Responses API

OpenAI has two Harn paths. The default path is the generic
OpenAI-compatible chat-completions adapter. The native Responses path is
selected explicitly with
`harness.llm.call(..., {provider: "openai", api_mode: "responses"})`.

Responses mode is for OpenAI-native hosted tools, remote MCP connectors,
previous-response chaining, background jobs, and provider-side
truncation/compaction controls. Ordinary Harn `tools` still work in this mode
and Harn executes, approves, and audits them locally. Use `provider_tools` only
when OpenAI should execute the hosted tool or remote MCP connector. In that case
OpenAI owns per-tool execution and approval according to the tool config; Harn
records provider-native IDs, normalized
`provider_tool_call` blocks, and `provider_response_id`, but it does not
locally mediate each remote call.

Providers whose catalog entry declares `responses_api`, including Vercel AI
Gateway, use the same request and response normalization with their own base
URL and credentials. For example, select the Gateway Responses endpoint with
`provider: "vercel_ai_gateway"` and `api_mode: "responses"`. Harn does not
inherit OpenAI-only hosted tools or remote-MCP claims through a gateway unless
that provider declares them itself.

### Capability matrix + `harn.toml` overrides

The provider support table is generated from
`crates/harn-provider-catalog/src/capabilities.toml` and matched against the
`(provider, model)` pair at call time. Scripts can query the effective
capability surface without carrying vendor-specific knowledge:

```harn
const caps = harness.llm.provider_capabilities(
  "anthropic", "claude-opus-4-7",
)
// {
//   native_tools: true, text_tool_wire_format_supported: true,
//   preferred_tool_format: "native", tool_mode_parity: "unknown",
//   tools: true, defer_loading: true,
//   tool_search: ["bm25", "regex"], max_tools: 10000,
//   prompt_caching: true, thinking: true, vision_supported: true,
//   interleaved_thinking_supported: true,
//   message_wire_format: "anthropic",
//   native_tool_wire_format: "anthropic",
//   prefers_xml_scaffolding: true,
//   structured_output_mode: "xml_tagged",
//   supports_assistant_prefill: false,
//   prefers_xml_tools: true,
//   batch_api: true,
//   batch_wire_format: "anthropic_messages",
//   batch_input_mode: "inline_requests",
//   batch_discount_percent: 50,
//   batch_turnaround_hours: 24,
//   thinking_block_style: "thinking_blocks",
// }

// Gate on `tools` for "can this route
// call tools at all" — true for either
// native or text-format tool wire. Inspect `native_tools` or
// `text_tool_wire_format_supported`
// directly when you need to distinguish.
// Presets use `preferred_tool_format`
// when it is present, which keeps known
// native/text divergences in capability
// data instead of provider-name branches.
// `agent_loop` uses the same field when
// `tool_format` is unset or `"auto"`;
// missing recommendations fall back to
// text tools and emit `capability_gap`.
if caps.tools && "bm25" in caps.tool_search {
  harness.llm.call(prompt, sys, {
    tools: registry,
    tool_search: "bm25",
  })
}
```

Provider-specific rows also expose `responses_api`, `hosted_tools`,
`remote_mcp`, `conversation_state`, `compaction`, `background_mode`,
`batch_api`, and `tool_approval_policy` when that provider supports them.

The same matrix is the source of truth for Harn's default tool-calling
mode. Alias-level `tool_format` still wins when set explicitly, but
otherwise `preferred_tool_format` chooses `agent_loop(harness, ...)` and `models info`
tool mode for that provider/model route. Rows that do not set it infer
`native` when `native_tools = true` and `text` otherwise. Rows can set
`text_tool_wire_format_supported = true` for runtimes where Harn's text-tool
contract is the reliable tool path, and can mark `tool_mode_parity` /
`tool_mode_parity_notes` when native and text modes are known not to be
interchangeable. If a caller explicitly forces a conflicting `tool_format`,
the agent loop emits a `tool_format_override` transcript event; pass
`tool_format_override_reason` when intentionally forcing a catalog-marked
unreliable side. The non-empty reason also crosses the runtime admission seam,
so the requested channel and its tool schemas reach the provider unchanged.
`harn check` rejects that same conflict when the provider, model, and format are
all literal, so known-bad compositions fail before they consume tokens. Dynamic
routes stay under the runtime guard. Custom generation routes remain open-world,
while explicit prompt-cache controls require authored capability facts because
their lowering is provider-specific. Raw tool-bearing `harness.llm.call` options can use
the same reason to force a deliberate probe; they have no agent-loop override
event, but provider-call records expose the effective `tool_format` and
`native_tool_count`. Model-catalog display tags are derived
from this matrix too;
legacy `models.*.capabilities` entries are parsed for backwards compatibility
but do not override runtime capability resolution.

`harn eval coding-agent` now emits
`.harn-runs/coding-agent-bench/latest/tool_mode_parity_overlay.toml`, and
`harn provider capabilities promote-from-eval <overlay>` applies those
deterministic parity verdicts back into
`crates/harn-provider-catalog/src/capabilities.toml`.

The matrix also records format preferences that prompt renderers can use
without branching on provider names: XML vs. Markdown section scaffolding,
native JSON vs. delimited/XML-tagged structured-output preference, assistant
prefill support, developer-role instruction preference, XML text-tool prompt
preference, and the preferred thinking-block representation.

Projects override or extend the shipped table in `harn.toml` — useful
for flagging a proxied OpenAI-compat endpoint as supporting
`tool_search` ahead of a Harn release that knows about it natively:

```toml
# harn.toml
[[capabilities.provider.my-proxy]]
model_match = "*"
native_tools = true
defer_loading = true
tool_search = ["hosted"]
prompt_caching = true
thinking_modes = ["effort"]

# Shadow the built-in Anthropic rule to force client-executed
# fallback on every Opus call (e.g. while a regional outage is
# active):
[[capabilities.provider.anthropic]]
model_match = "claude-opus-*"
native_tools = true
defer_loading = false
tool_search = []
prompt_caching = true
thinking_modes = ["enabled"]
```

Provider-wide defaults can be declared under
`[capabilities.provider_defaults.<name>]`; rule entries override those
defaults for matching models. By default the **first matching rule wins** and
every field it leaves unset resolves from provider / built-in defaults. A rule
that sets `extends = true` instead contributes only the fields it names and
lets resolution continue to later matching rules (then the `provider_family`
chain, then defaults) to fill the rest — so an overlay can tweak one field of a
shipped row without copying the whole row verbatim and freezing its other
fields against catalog updates. Each `[[capabilities.provider.<name>]]` entry
accepts these fields:

| Field | Type | Purpose |
|---|---|---|
| `model_match` | glob string | Required. Matched against the lowercased model ID. Leading/trailing `*` or a single middle `*` supported. |
| `version_min` | `[major, minor]` | Narrows the match to a parseable version (Anthropic / OpenAI extractors). Rules where `version_min` is set but the model ID won't parse are skipped. |
| `extends` | bool | When true this matching rule contributes only the fields it sets and resolution continues to later matching rules and defaults for the rest (field-wise fall-through). Omitted / false keeps first-match-wins. |
| `native_tools` | bool | Whether the provider accepts a native tool-call wire shape. |
| `text_tool_wire_format_supported` | bool | Whether the provider/model route can use Harn's text-tool contract. Defaults to true for shipped rules unless disabled. |
| `preferred_tool_format` | string | Optional preset default, `native` or `text`; inferred from `native_tools` when omitted. |
| `tool_mode_parity` | string | Native/text interchangeability status: `interchangeable`, `unknown`, `native_unreliable`, `text_unreliable`, `native_only`, `text_only`, or `unsupported`. |
| `tool_mode_parity_notes` | string | Optional explanation for known non-interchangeable routes. |
| `tool_format_justification` | table | Why this row chose native vs text tools. Required on self-hosted rows that set `native_tools` or `preferred_tool_format`. One of `{ measured = "<receipt of THIS runtime>" }`, `{ assumed = "<why the pin holds, and the rollback>" }`, or `{ mirrors = { provider = "...", model_match = "..." } }`. A comment that cites a sibling is not a receipt. A `mirrors` link must stay in sync with the cited row (#6829). |
| `message_wire_format` | string | Shared request/response message format: `openai`, `anthropic`, `gemini`, or `ollama`. |
| `live_endpoint_family` | string | Which synchronous endpoint a route dispatches to when its dialect serves more than one: `gemini_generate_content` (default) or `gemini_interactions`. Absent for dialects with a single live endpoint. Independent of `batch_wire_format` — Gemini Batch stays `generateContent`-shaped either way. |
| `decision_upstream_provider` | string | Exact serving-provider pin for a native gateway decision route. Required for `vercel_evaluate`; it can differ from the model author. |
| `native_tool_wire_format` | string | Native tool definition shape for shared helpers: `openai` or `anthropic`. Gemini and Vertex accept Harn's canonical tool definitions and their adapters emit Google `functionDeclarations`. |
| `defer_loading` | bool | Whether `defer_loading: true` on tool definitions is honored server-side. |
| `tool_search` | list of strings | Native `tool_search` variants, preferred first. Anthropic: `["bm25", "regex"]`. OpenAI: `["hosted", "client"]`. Empty = no native support (client fallback only). |
| `responses_api` | bool | Whether Harn exposes this route through the native OpenAI Responses path. Generic OpenAI-compatible providers do not claim this even when they inherit other OpenAI-family capabilities. |
| `hosted_tools` | list of strings | Provider-hosted tool kinds Harn can pass through without local execution, such as `web_search`, `file_search`, `code_interpreter`, or `mcp` / `remote_mcp`. |
| `remote_mcp` | bool | Provider-hosted remote MCP connectors are available. |
| `conversation_state` | bool | Provider-managed previous-response chaining is available. |
| `compaction` | bool | Provider-side truncation/compaction controls are available. |
| `background_mode` | bool | Provider-side background jobs are available. |
| `batch_api` | bool | The route can be submitted through a provider-side asynchronous Batch API for offline, non-interactive work. |
| `batch_wire_format` | string | Provider batch request/result family: `openai`, `anthropic_messages`, `gemini`, `mistral`, `fireworks`, `xai`, or `bedrock`. |
| `batch_input_mode` | string | Batch submission mode: `jsonl_file`, `inline_requests`, or `jsonl_or_inline`. |
| `batch_discount_percent` | int | Published discount versus equivalent synchronous traffic, when known. |
| `batch_turnaround_hours` | int | Published target or maximum turnaround window, in hours, when known. |
| `batch_max_requests` | int | Published maximum request/item count per batch, when known. |
| `batch_max_input_bytes` | int | Published maximum submitted request-file/body size in bytes, when known. |
| `batch_result_retention_days` | int | Published provider-side result artifact retention window, when known. |
| `batch_result_ordering` | string | Result ordering contract: `custom_id_rejoin`, `provider_ordered`, or `unknown`. |
| `batch_partial_failure` | string | Partial failure semantics: `per_request`, `whole_batch`, or `unknown`. |
| `batch_cancellation` | string | Cancellation support: `supported`, `not_supported`, or `unknown`. |
| `batch_security_notes` | list of strings | Non-secret provider storage/security notes safe to surface in catalogs and receipts. |
| `batch_operational_notes` | list of strings | Non-secret submit, retry, and rejoin constraints safe to surface in catalogs and receipts. |
| `batch_regions` | list of strings | Explicit regions where this provider/model batch route is supported. Empty means the capability is not region-scoped. |
| `tool_approval_policy` | string | Approval policy story for provider-executed tools, for example `provider_or_harn`. |
| `max_tools` | int | Cap on tool count. `harn lint` will warn if a registry exceeds the smallest cap any active provider advertises. |
| `prompt_caching` | bool | Provider-side prompt caching is available. |
| `prompt_cache_ttls` | list of strings | Explicit prompt-cache TTL values Harn can request, such as `5m` and `1h`. Empty means the route may cache but has no explicit TTL request knob. |
| `cache_breakpoint_style` | string | Request marker strategy when caching is explicit: `none`, `top_level`, or `last_block`. |
| `prefers_xml_scaffolding` | bool | Logical prompt sections should prefer XML tags such as `<task>` / `<examples>`. |
| `prefers_markdown_scaffolding` | bool | Logical prompt sections should prefer Markdown headings such as `## Task`. |
| `structured_output_mode` | string | Preferred logical structured-output shape: `native_json`, `delimited`, `xml_tagged`, or `none`. Separate from the transport-level `structured_output` strategy. |
| `supports_assistant_prefill` | bool | Provider/model route accepts an assistant-role prefill message. |
| `prefers_role_developer` | bool | Durable instructions should use OpenAI's `developer` role rather than `system`. |
| `prefers_xml_tools` | bool | Text-rendered tool specs should use XML wrappers rather than JSON-schema prose. |
| `thinking_block_style` | string | Preferred transcript thinking style: `none`, `thinking_blocks`, `reasoning_summary`, or `inline`. |
| `thinking_modes` | list of strings | Supported script-facing thinking modes. Values are `enabled`, `adaptive`, or `effort`. |
| `reasoning_wire_format` | string | Non-standard OpenAI-compatible reasoning request shape: `openrouter` or `enabled`. |
| `reasoning_effort_supported` | bool | Provider accepts a `reasoning_effort` request field for effort-capable models. |
| `reasoning_none_supported` | bool | Provider accepts `reasoning_effort: "none"` as true reasoning-off instead of flooring at `minimal`. |
| `thinking_off_type` | string | Anthropic `thinking.type` sent for `thinking: false` where reasoning can be disabled: `disabled` (default), or `between_tools` for Claude Sonnet 5.5, which rejects `disabled`. An unknown value fails capability loading. |
| `interleaved_thinking_supported` | bool | `thinking: true` can request Anthropic's `interleaved-thinking-2025-05-14` beta header. |
| `anthropic_beta_features` | list of strings | Anthropic beta feature names always requested for this provider/model route. |
| `vision_supported` | bool | Image content accepted by the provider/model route. |
| `image_url_input_supported` | bool | Image content may reference remote URLs. Set false for routes that require base64 images. |
| `file_upload_wire_format` | string | Upload API family used by `files.upload`: `anthropic` or `gemini`. |
| `temperature_supported`, `top_p_supported`, `top_k_supported`, `seed_supported`, `frequency_penalty_supported`, `presence_penalty_supported`, `stop_supported` | bool | Portable generation-option admission facts. An authored `false` rejects caller intent before provider transport; an unknown custom generation route remains open-world. |
| `advanced_generation_options` | list of strings | Authored wire lowerings for `logprobs`, `logit_bias`, `min_p`, `repetition_penalty`, `prediction`, `verbosity`, and `mirostat`. Absence rejects caller intent, including on custom routes. |
| `supports_parallel_tool_calls` | bool | Whether `parallel_tool_calls` has a provider-native lowering. Absence rejects caller intent, including on custom routes. |
| `thinking_disable_directive` | string | In-prompt directive (e.g. `"/no_think"` for Qwen3 chat templates) auto-prepended to the system message when the resolved `thinking` is `Disabled`. Lets script authors write `thinking: false` uniformly across providers without learning per-template prompt directives. Idempotent — never injected twice. |

Harn resolves `message_wire_format` and `live_endpoint_family` once per call.
That one dialect contract builds the request, selects the stream grammar,
parses the final response, and classifies provider errors. A custom proxy must
declare the wire format it actually speaks; response headers do not switch a
call to another provider parser. See [LLM dialect
ownership](../dev/llm-dialect-contract.md) for the design boundary.

In the generated catalog, `capability_tags` includes `tools` exactly when
`tool_support.native` or `tool_support.text` is true, and `tool_search` exactly
when `tool_support.tool_search` is nonempty. Decision-only and embedding models
have neither tag; tool support requires the `text_generation` operation.

`tool_mode_parity` is a *declaration* about a route, and it is always
present: when no capability row states one, it is computed from
`native_tools` and `text_tool_wire_format_supported`. The two used to be
indistinguishable, so a consumer gating on the verdict could act on a
fallback as if it were a finding (#5885). The catalog now publishes
`tool_support.parity_source` alongside it:

| Value | Meaning |
|---|---|
| `declared` | A capability row states the verdict outright. |
| `derived` | Nobody stated one; computed from `native_tools` / `text_tool_wire_format_supported`. Treat as "not established". |

Neither is a measurement. A forced-format sweep is separate evidence and
lands in `tool_support.empirical_parity`, which carries the verdict together
with native/text pass rates, a sample size, a confidence, and when it was
run. `harn provider catalog matrix --empirical <overlay>` fills it. A guard
that needs empirical grounding should read `empirical_parity`, not `parity`.

Self-hosted rows that set `native_tools` or `preferred_tool_format` must
also set `tool_format_justification`. A comment that cites a sibling is
not a receipt: if the cited row later flips, the dependant has to fail the
catalog audit or be re-measured (#6829). The field has three tiers:

- `measured` — a probe of THIS runtime. Name what was run and when.
- `assumed` — no probe exists yet. State what the pin rests on and how to
  roll it back. Vendor documentation is `assumed`, not `measured`.
- `mirrors` — a structural link to another row, which must exist and must
  resolve to the same native/text decision.

The tier is the point. The gate cannot tell a real probe from invented
prose, so the invariant it can hold is that an unprobed row says so.
Most self-hosted rows are honestly `assumed` today; that debt is meant to
be visible and greppable, and a row is promoted to `measured` only when a
receipt actually exists.

For `local`, `llamacpp`, `mlx`, and `ollama`, the running server gets the last
word. `harness.llm.probe_provider_capabilities(provider, model)` performs one
short network probe. Harn also calls this path before a model request chooses
its tool format. Harn caches the result for that endpoint. Ollama results also
include the model because one daemon can hold packages with different
templates.

- llama.cpp and compatible `local` or `mlx` routes try `GET /props`. Native
  tools require both `supports_tools` and `supports_tool_calls` in
  `chat_template_caps`.
- Ollama calls `POST /api/show` and checks whether `capabilities` contains
  `tools` for the requested model.
- A measured answer overrides the matching catalog row for the current
  process. It doesn't rewrite the catalog.
- A missing, rejected, or malformed probe keeps the explicit fenced-JSON
  catch-all. Harn logs a warning and continues with the model call.

`harness.llm.provider_capabilities(provider, model)` reads the catalog and any
cached probe result without using the network. Its `runtime_probe` field is
`nil` before a probe runs. Afterward, the field contains `status`, a
credential-free `endpoint`, `detail`, `native_tools`, and
`supports_parallel_tool_calls`. `status` is `measured` or `unavailable`.
See llama.cpp's [`/props` response](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md#get-props)
and Ollama's [`/api/show` response](https://docs.ollama.com/api/show)
for the upstream fields.

The returned `reasoning_effort_levels` lists the route's declared effort
ladder from lowest to highest. An empty list means unknown or unrestricted,
so it does not prove that any particular effort is supported.

First match wins. User rules for a given provider are consulted
before the shipped rules — so the order inside the TOML file matters
(place more specific patterns above wildcards).

`[provider_family]` declares sibling providers that inherit rules
from a canonical family. The shipped table routes OpenRouter,
Together, Groq, DeepSeek, Fireworks, HuggingFace, DashScope, local
vLLM, llama.cpp, and MLX to `[[provider.openai]]` by default.

Two programmatic helpers mirror the `harn.toml` path for cases where
editing the manifest is awkward:

- `harness.llm.provider_capabilities_install(toml_src)` — install overrides from
  a TOML string (same layout as `capabilities.toml`, without the
  `capabilities.` prefix: just `[[provider.<name>]]`). Useful when a
  script detects a proxied endpoint at runtime.
- `harness.llm.provider_capabilities_clear()` — revert to shipped defaults.

Batch APIs are modeled as Harn provider capability data instead of Burin eval
branches. `harness.llm.provider_capabilities(provider, model)` reports an effective
`batch_api` flag from the provider catalog's `batch` feature plus any
model-specific capability row, and only reports lifecycle details when that
effective flag is true: provider wire/input shape, published limits,
custom-id/result ordering, partial-failure behavior, cancellation support,
retention, non-secret storage notes, and non-secret operational notes such as
submit retry safety or provider grouping constraints. Use batch lanes only for
asynchronous work that does not need turn-by-turn tool feedback: offline
grading, prompt/corpus refreshes, distillation jobs, and low-priority eval
analysis.
Live coding-agent loops still need synchronous provider calls because every
tool result influences the next model turn. Meter-stick pass@1 gates must keep
batch-derived judge/corpus evidence separate from live interactive agent-loop
evidence unless a future Harn resumable batch-step protocol makes those runs
behaviorally comparable. `harn models batch plan` also reports
`batch.harn_live_adapter` so provider capability stays distinct from Harn's
current live submit/status/download implementation: routes without a live
adapter are still useful for manifest/prepare dry runs, but need a provider
adapter before Harn will submit them on the network. `harn models batch
manifest` turns a JSONL request ledger into a durable, grouped manifest with
stable request ids and row hashes. Request rows may set `endpoint` when a
provider supports more than one batchable route; for example OpenAI-compatible
rows can use `endpoint: "/v1/responses"` instead of the default
`/v1/chat/completions`, and Harn carries that endpoint into the prepared JSONL
line and batch create body. Batch rows must be non-streaming. `stream: true` is
rejected during manifest/prepare before Harn writes provider request files or
submits anything, because provider batch APIs return results asynchronously via
output/error files instead of streaming chunks. `harn models batch prepare` then
writes provider-native request files plus a deterministic receipt. `harn models
batch submit` consumes that receipt, validates request-file hashes, dry-runs
without network calls when requested, and submits supported provider jobs using
provider API credentials. `harn models batch status` reads the submission
receipt and polls provider lifecycle state behind the same Harn boundary.
`harn models batch download` consumes status receipts for completed jobs and
writes provider result files plus a durable results receipt. `harn models batch
execute` now owns that whole sequence as a resumable,
lock-serialized execution directory. Each advance validates the full digest
chain and records provider create intent before a side effect; ambiguous
acceptance is reconcile-only unless the adapter explicitly declares a
deterministic create token. Terminal `harn models batch rejoin` normalizes
provider result rows and quarantines incomplete, duplicate, malformed, failed,
or hash-mismatched results before downstream consumption. The lower-level
commands remain useful for inspecting individual lifecycle stages, while
product integrations should use the durable execution receipt rather than
sequencing those stages themselves.
Provider batch envelopes, submission state, and poll/download/rejoin logic stay
in Harn instead of host products.

Current live batch adapters cover OpenAI, Azure OpenAI, OpenAI-compatible Groq,
Together, and Parasail, Gemini File API JSONL batches, Anthropic Messages,
Mistral, Fireworks dataset batches, xAI, and explicit Amazon Bedrock
model/region rows. Azure uses its canonical `/openai/v1` Files and Batch routes
with either `AZURE_OPENAI_API_KEY` or an Azure bearer token. Bedrock request
rows use `{recordId, modelInput}` and require `provider_policy` fields for
`region`, `role_arn`, `input_s3_uri`, and `output_s3_uri`; the host resolves the
AWS SDK credential chain and signs S3 plus Bedrock control-plane requests.
Other catalogued batch providers remain
prepare/dry-run only until Harn has a provider adapter for their submission and
result APIs.

### Packaged provider adapters via `[llm]`

Projects and installed packages can also contribute provider definitions,
aliases, inference rules, and model defaults directly from `harn.toml`
under `[llm]`. The schema matches `providers.toml`, but the merge is
scoped to the current run:

```toml
[llm.providers.my_proxy]
base_url = "https://llm.example.com/v1"
chat_endpoint = "/chat/completions"
completion_endpoint = "/completions"
auth_style = "bearer"
auth_env = "MY_PROXY_API_KEY"

[llm.aliases]
my-fast = { id = "vendor/model-fast", provider = "my_proxy" }
```

Load order is:

1. built-in defaults
2. the embedding host's `HARN_HOST_PROVIDERS_CONFIG` overlay, when set
3. `HARN_PROVIDERS_CONFIG` when set, otherwise `~/.config/harn/providers.toml`
4. the root project's `[llm]` table

The provider files in steps 2-4 are overlays, so a starter file can set
`default_provider` or aliases without copying every built-in provider
definition. Project manifests can therefore configure provider adapters and
model aliases without editing Rust-side registration code.

For Ollama's OpenAI-compatible chat endpoint, declare the response adapter
alongside the endpoint. Keep the route's `message_wire_format = "ollama"` in
the model capability row:

```toml
[llm.providers.ollama]
chat_endpoint = "/v1/chat/completions"
chat_api_adapter = "ollama_openai_compat"
```

This selects OpenAI Chat Completions SSE decoding while mapping request values
to fields the Ollama `/v1` server consumes. The adapter rejects Ollama-only
sampling options it cannot carry. `/v1` does not carry `num_ctx` or
`keep_alive`; use an Ollama Modelfile for context sizing and native `/api/chat`
when those runtime controls are needed. These fields follow
[Ollama 0.34's compatibility handler](https://github.com/ollama/ollama/blob/v0.34.0/openai/openai.go).

An overlay declaring `chat_endpoint` replaces the endpoint and its adapter
together. Omitting `chat_api_adapter` restores the provider/model's default
request and response handling. For Ollama, an endpoint-only `/api/chat`
override therefore restores native Ollama handling. Declare
`chat_api_adapter = "ollama_openai_compat"` whenever selecting `/v1/chat/completions`.

An adapter-only overlay changes the adapter while retaining the endpoint.
`chat_api_adapter = "model_default"` explicitly selects the default handling.
Overlays declaring neither field preserve both values.

[`harn provider dispatch-explain`](../cli-reference.md#harn-provider-dispatch-explain)
reports the effective endpoint, adapter, and source layer for each field.

### Managed provider supply

A product or hosted gateway that supplies provider credentials can declare an
OpenAI-compatible transport as managed supply without inventing a synthetic
model catalog:

```toml
[providers.product_gateway]
base_url = "https://gateway.example.com/v1"
chat_endpoint = "/chat/completions"
auth_style = "bearer"
auth_env = "PRODUCT_INFERENCE_GRANT"
managed_supply = { version = 2 }
```

Callers still select an ordinary Harn catalog model. Harn uses that model's
owning provider for prompt, tool, sampling, context-window, and streaming
capabilities, while `product_gateway` owns only HTTP framing and auth. Before
egress Harn adds this versioned request extension:

```json
{
  "harn_managed_supply": {
    "version": 2,
    "logical_route": {
      "provider": "openai",
      "model": "gpt-5.4-mini",
      "capability_fingerprint": "<64 hex characters>"
    },
    "inference_boundary": {
      "reach": "any_hosted",
      "allow_training_discounts": false
    }
  }
}
```

The fingerprint covers Harn's complete resolved live capability projection
(route identity and batch-only fields are deliberately excluded). A gateway
pinned to the same Harn release verifies it before selecting a physical route
with the same fingerprint; this makes Harn's catalog the contract instead of
requiring products to copy capability tables.

Version 2 requires the caller's resolved inference boundary. Harn captures the
trusted host ceiling and any tighter call scope once, and retains that same
request for terminal receipt validation. Missing, malformed, and version 1
authority are refused; there is no implicit hosted grant. Managed supply uses
the OpenAI chat-completions transport; ACP, Responses and other wire adapters
are refused before dispatch. Every declared managed provider enters the same
request and receipt wrapper. Provider wire overrides cannot replace the
captured `harn_managed_supply` authority. The managed relay
must also declare its own researched data policy. A model's physical provider
policy does not establish how the relay handles prompts.

Before provider egress, `compatible_served_route` checks the physical model
against that boundary through Harn's shared admission decision. Equal
capability fingerprints do not establish equal weight class or training policy.
The hosted wire adapter sends no opt-out controls, so a planned control cannot
justify admission. A gateway may enforce a stricter no-training floor.

Every successful JSON response, or the terminal SSE frame of a streaming
response, must contain a `harn_managed_supply` receipt with `version`,
`request_id`, `served_route`, non-negative `input_tokens` and `output_tokens`,
decimal-string `cost_usd`, `cost_basis`, `capability_mode`, and typed
`routing_attempts`. Managed supply v2 requires `capability_mode = "exact"`;
each attempt reports only its route, typed outcome, elapsed time, optional HTTP
status, and a safe gateway detail code. Provider payloads and credential names
do not cross this audit boundary. The served route carries its own capability
fingerprint.
Harn rejects a nominal HTTP success when the receipt is absent or invalid and
uses a valid receipt as the authoritative served model, token count, and cost
for normal usage/transcript accounting. Direct providers neither send nor
require this extension.

The public Rust DTOs, fingerprint implementation, request validator, and
compatible-served-route constructor live in `harn_vm::llm::managed_supply`, so
Rust gateways consume the owning types and policy directly instead of copying
catalog checks.

Hosted OpenAI-compatible gateways should also deserialize messages, function
tools, and generation options through `HostedChatRequest`, then call
`hosted_openai_request(provider, model, request)` for physical provider egress.
That projection is closed: hosted tenancy, routing, and accounting metadata
cannot enter the third-party body. It uses the ordinary provider encoder for
token limits, tool schemas, message history, and reasoning fields. The provider catalog's
`stream_usage_accounting` field controls whether the documented
`stream_options.include_usage` extension is emitted; an absent declaration
fails closed.

When stream accounting is undeclared, Harn observes counters that arrive after
the content finishes and waits for a usage receipt, the protocol's end marker,
or the response body to close. A finish frame that already reports usage can
complete immediately. Omitted counters remain unknown, including when the
stream reports no accounting at all. Harn requests `stream_options.include_usage`
only for routes that declare that extension; managed gateways retain their
separate authoritative receipt.

The returned `HostedOpenAiRequest` has private fields. Serialize it directly
with Serde when sending the request. It rejects routes that use another
provider dialect before encoding.

Message strings preserve empty text. The ordinary text-tool history adapter can
leave an assistant message with no prose, and a tool can return an empty file.
The hosted contract accepts those strings. The shared encoder then applies the
route's message rules, including tool-history normalization. Tool-call
identifiers, media payloads, and closed message fields remain validated.

### Model operations

Model rows declare `operations` as a closed set of `text_generation`,
`embedding`, and `decision`. Catalog schema 11 requires the normalized set on
every exported model and preserves it through runtime reload and the generated
Harn, TypeScript, and Swift bindings. Unknown operation names fail decoding.

An older source row without `operations` retains its existing job: `embedding`
when it has `embedding_dim`, otherwise `text_generation`. This compatibility
rule never grants `decision`. An explicit set replaces the legacy inference.
Catalog validation requires embedding dimensions and the embedding operation
to agree. Output modalities and tool support are projected from operations, so
a decision-only row does not advertise text generation or text tools.

Predicate evaluation requires a declared `decision` operation. How that
operation is dialled is a separate, typed capability, because decision
endpoints are not interchangeable chat endpoints: a capability rule names a
closed `decision_protocol` of `typesafe_system_one`, `vercel_evaluate`,
`openrouter_decisions`, or `structured_llm`, alongside `decision_question_kinds`
and, for the native protocols, published `decision_limits`. An unknown protocol
fails the capability load rather than falling back to the chat backend.

`structured_llm` is the one protocol that dials the ordinary chat endpoint, so a
route using it needs `text_generation` as well. A native decision route needs
`decision` alone and must not inherit a chat transport. Declaring an operation
does not establish model quality. See the
[predicate contract](../predicates.md) for check-time admission.

### Field-wise catalog patches with `[patch.models]`

An overlay's `[models.<id>]` table replaces the whole model row, which is
the right tool for adding a route but the wrong one for tweaking a single
field: copying a large baseline row verbatim freezes every other field
against future catalog updates. `[patch.models.<id>]` instead merges just
the named fields into the existing row:

```toml
# Only these two fields change; the rest of the baseline row
# (name, pricing.input_per_mtok, capabilities, ...) stays live.
[patch.models."deepinfra/openai/gpt-oss-120b"]
stream_timeout = 1200.0

[patch.models."deepinfra/openai/gpt-oss-120b".pricing]
output_per_mtok = 2.5
```

Patch rules:

- Nested tables merge recursively; scalars **and arrays** replace the base
  value wholesale (no element-wise array merge).
- Within one overlay, `[models.<id>]` whole-row replacement applies before
  `[patch.models.<id>]`, so patch fields win.
- Patches are **sticky** across layers: they re-apply after every later
  layer's merge, including a later layer's whole-row replacement of the
  same id. A patch means "always tweak this field", not "tweak it once".
- A patch whose target row does not exist yet is held silently and applies
  as soon as a later layer contributes the row.
- A patch that produces a type-invalid row warns once and keeps the
  unpatched row.

The same schema works at every overlay layer, including `harn.toml`
`[llm]` sections (`[llm.patch.models.<id>]`). Pair it with `[suppress]`
(route suppression) and whole-row `[models.<id>]` replacement — the three
tools cover field tweaks, route removal, and route addition/renames
without forking the baseline catalog.

### Auditing an overlay with `overlay-audit`

Overlays rot quietly. An entry that restates the baseline keeps winning the
merge after upstream changes, so a pricing or context-window refresh reaches
everything except the routes someone once copied. A whole-row `[models.<id>]`
copy is worse: it also drops every baseline field it forgot to restate —
`strengths`, `tier`, a deprecation marker, sometimes `wire_model` — and the
loss looks exactly like upstream never having the field.

`overlay-audit` reads one overlay and reports the entries that no longer earn
their keep:

```console
$ harn provider catalog overlay-audit --overlay path/to/providers.toml
path/to/providers.toml: 3 findings

  delete — the merged catalog is identical without them (1)
    aliases.opus48

  review — nothing in the catalog matches; may be a route that arrives later (1)
    suppress.routes."openrouter:Qwen/Qwen3.5-9B" -> missing route openrouter:Qwen/Qwen3.5-9B

  narrow to a field patch — also restores baseline fields the row drops (1)
    models.claude-opus-4-8 — hands back name, provider, context_window, pricing
      restores deprecated, superseded_by, strengths, tier
      [patch.models.claude-opus-4-8]
      capabilities = ["tools", "vision", "streaming", "prompt_caching", "adaptive_thinking"]
```

Each suggestion is checked by construction: the audit re-runs the real merge
with the entry removed or rewritten and confirms the resulting catalog. A
`restores ...` line marks the one case where applying the fix *changes* the
shipped catalog — by handing those fields back to the baseline. That is
usually the point, but read the regenerated artifact before committing, and
pin a field in the patch if the overlay means to keep its own value. Note
that a restored row-level field can outrank an overlay rule: a row carrying
`tier` beats any `[[tier_rules]]` entry that used to match it.

`--check` fails on the findings whose fix the audit can prove safe from the
merge itself. Two kinds are reported but never gate, because only a human can
judge them:

- An ordered `[[inference_rules]]` / `[[tier_rules]]` entry that duplicates a
  baseline rule. Overlay rules are *prepended*, so deleting the duplicate can
  change which rule wins for inputs that also match something in between.
- An entry matching nothing in the catalog. The catalog is not the whole
  universe of routes: a `[model_defaults."qwen3.6:*"]` glob or a `[suppress]`
  entry can legitimately speak about routes that arrive later — Ollama image
  tags discovered at runtime, a locally installed GGUF, a stale route some
  upstream `/v1/models` listing still returns.

Run it with the same Harn build that consumes the overlay. The audit answers
"does this entry still say anything the baseline does not", and the baseline
is whichever release the product pins.

`--json` emits the findings as data, including the suggested patch body.

### ACP agent providers

External ACP agents can be registered as LLM providers by declaring
`protocol = "acp"`. Harn launches the configured command over stdio, performs
`initialize`, creates a session, sends the `harness.llm.call` prompt as
`session/prompt`, and collects `agent_message_chunk` updates into the normal
`LlmResult`.

```toml
[llm.providers.codex_acp]
protocol = "acp"
command = "codex-acp"
args = []
auth_style = "none"
cwd = "."
mcp_servers = []
```

Provider-specific call overrides use the provider name as the option key:

```harn
const answer = harness.llm.call("Summarize the current workspace", nil, {
  provider: "codex_acp",
  model: "default",
  codex_acp: {
    cwd: harness.fs.cwd(),
    args: ["--profile", "default"],
    mcpServers: [],
  },
})
```

The adapter treats host-mediated ACP requests conservatively: it cancels
`session/request_permission` and returns method-not-found for other client
methods instead of granting file, shell, or UI authority through an LLM
provider call. Use `harn serve acp` when a real editor or host should own those
permissions.

## Provider API details

### Anthropic

- Endpoint: `https://api.anthropic.com/v1/messages`
- Auth: `x-api-key` header
- API version: `2023-06-01`
- System message sent as a top-level `system` field

### OpenAI

- Endpoint: `https://api.openai.com/v1/chat/completions`
- Auth: `Authorization: Bearer <key>`
- System message sent as a message with `role: "system"`

### OpenRouter

- Endpoint: `https://openrouter.ai/api/v1/chat/completions`
- Auth: `Authorization: Bearer <key>`
- Same message format as OpenAI

### Cerebras

- Endpoint: `https://api.cerebras.ai/v1/chat/completions`
- Auth: `Authorization: Bearer <CEREBRAS_API_KEY>`
- Qwen 3.8 27B accepts `effort: "none"`, `"low"`, `"medium"`, and `"high"`.
  `"none"` disables reasoning. GPT-OSS 120B accepts only `"low"`, `"medium"`, and `"high"`.
- Streamed responses report input and output usage. See the
  [Cerebras reasoning guide](https://inference-docs.cerebras.ai/capabilities/reasoning)
  for provider defaults and response formats.

### Vercel AI Gateway

- Endpoint: `https://ai-gateway.vercel.sh/v1/chat/completions` or `/v1/responses`
- Auth: `Authorization: Bearer <AI_GATEWAY_API_KEY>`; the longer
  `VERCEL_AI_GATEWAY_API_KEY` spelling is also accepted
- Models use creator/model wire ids. Collision-free Harn catalog ids and
  aliases such as `vercel-claude-haiku-4.5` resolve to those ids
  automatically.
- Model capabilities follow the routed creator/model family, so Claude,
  Gemini, OpenAI, and open-weight routes keep their distinct tool, reasoning,
  caching, multimodal, and structured-output behavior.
- Pass Gateway routing controls through the provider override rather than
  coupling scripts to a second routing abstraction:

```harn
harness.llm.call("Summarize the change.", nil, {
  provider: "vercel_ai_gateway",
  model: "vercel-claude-haiku-4.5",
  vercel_ai_gateway: {
    providerOptions: {
      gateway: {
        sort: "cost",
        models: ["google/gemini-3.5-flash-lite"],
      },
    },
  },
})
```

The returned `telemetry.provider_metadata` preserves Gateway routing attempts,
the resolved upstream, and exact billed cost without baking Vercel's metadata
schema into Harn.

### HuggingFace

- Endpoint: `https://router.huggingface.co/v1/chat/completions`
- Auth: `Authorization: Bearer <key>`
- Use `HF_TOKEN` or `HUGGINGFACE_API_KEY`
- Same message format as OpenAI

### Ollama

- Endpoint: `<OLLAMA_HOST>/api/chat`
- Default host: `http://localhost:11434`
- No authentication required
- Same message format as OpenAI
- Qwen3.6, Devstral Small 2, and Gemma4 local aliases default to Harn's
  text-tool contract. Native tool calling remains opt-in for model-specific
  experiments, because local runtime parsers can lag current model templates.
- Harn applies shared runtime settings to Ollama chat, completion,
  context-window fallback, and warmup requests. `HARN_OLLAMA_NUM_CTX` wins over
  `OLLAMA_CONTEXT_LENGTH` and `OLLAMA_NUM_CTX`, then defaults to `32768`.
  `HARN_OLLAMA_KEEP_ALIVE` wins over `OLLAMA_KEEP_ALIVE`, then defaults to
  `30m`; `forever`, `infinite`, and `-1` normalize to numeric `-1`, while
  `default` normalizes to `30m`. Hosts that persist IDE preferences should pass
  the raw stored values via `HARN_OLLAMA_*` and let Harn own validation and
  defaults. `HARN_OLLAMA_UNLOAD_GRACE_MS` wins over `OLLAMA_UNLOAD_GRACE_MS`
  and defaults to `10000`; when an Ollama stream produces no chunks for longer
  than this after the request starts, Harn emits one progress notification that
  the model is warming up.

#### Effective vs. loaded context (`num_ctx` semantics)

Ollama sets `num_ctx` once, when a model is **loaded** into memory. After
that, the runner keeps the same context window for its lifetime — a chat
request with a different `num_ctx` does *not* shrink an already-loaded
runner; Ollama unloads and reloads only when the requested value changes
substantially across requests.

`ollama ps` (and `GET /api/ps`) report `context_length` for each loaded
runner. That number is the **effective** context the runner will use, not
the model's declared maximum.

Common gotcha: a model whose Modelfile defaults to a large context (e.g.
`devstral-small-2:24b` defaults to `262144`) will be loaded at
that maximum if the first request to load it does not pass an explicit
`num_ctx`. Subsequent Harn calls with `HARN_OLLAMA_NUM_CTX=32768` then
appear to be ignored — they are not, but Ollama is reusing the larger
runner.

Inspect what is actually loaded vs. what Harn would request:

```bash
harn models info devstral-small-2 --verify --warm
```

The JSON output includes:

- `expected.num_ctx` / `expected.keep_alive` — what Harn injects into
  request bodies for this model.
- `loaded_runner.context_length` — what `/api/ps` reports for the
  matched runner, when present.
- `context_drift` — a remediation message when the two diverge.

If `context_drift` is set, force a reload with:

```bash
ollama stop devstral-small-2:24b
harn models info devstral-small-2 --verify --warm
```

The new warmup correctly passes `options.num_ctx`, so the next load
respects `HARN_OLLAMA_NUM_CTX` (or the catalog's
`runtime_context_window`, in that priority order).

### Local OpenAI-compatible server

- Endpoint: `<LOCAL_LLM_BASE_URL>/v1/chat/completions`
- Default host: `http://localhost:8000`
- No authentication required
- Same message format as OpenAI
- Harn tries llama.cpp's `/props` capability response. Servers without that
  route use the fenced-JSON tool fallback.

### llama.cpp OpenAI-compatible server

- Endpoint: `<LLAMACPP_BASE_URL>/v1/chat/completions`
- Default host: `http://127.0.0.1:8001`
- No authentication required
- Harn reads `/props` once per endpoint. The loaded template can enable native
  tools even when the catalog's conservative row uses fenced JSON.
- Qwen3 rules still enable `chat_template_kwargs` and `/no_think` handling
  when the model ID matches Qwen

### MLX OpenAI-compatible server

- Endpoint: `<MLX_BASE_URL>/v1/chat/completions`
- Readiness probe: `<MLX_BASE_URL>/v1/models`
- Default host: `http://127.0.0.1:8002`
- Default alias: `mlx-qwen3.6`
- No authentication required
- `mlx_lm.server` doesn't expose stable template capability data today. Harn
  records the unavailable `/props` probe and keeps the fenced-JSON fallback for
  an unknown model.

## Provider data controls

Providers differ in what they let a caller decide per request about whether the
request is retained and whether it is trained on. OpenAI takes `store: false`
on the request body; OpenRouter takes routing restrictions; Anthropic decides
it per organization with no request field at all. Harn keeps that per-provider
fact in the provider registry so every embedding host reads one answer instead
of deriving its own.

When a provider publishes different terms for different endpoints, the catalog
may attach data-use facts to a specific regional base URL. Harn applies that
declaration only to the matching resolved endpoint. Other regions and custom
base URLs remain unresearched unless the catalog declares their own policy. A
known training default does not imply that retention controls were researched.
Harn does not follow inference redirects from an endpoint with a scoped fact,
because the redirect target has not inherited that endpoint's data policy.

Ask for a posture in provider-neutral terms:

```harn
harness.llm.call({
  model: "gpt-6-sol",
  messages: messages,
  data_controls: "strictest_available",
})
```

`"default"` (the shipped default) sends nothing and lets the provider's own
server-side default apply. `"strictest_available"` applies every per-request
control the resolved provider declares.

### Reading the receipt

Asking is not the same as getting. Every response carries
`telemetry.data_controls` with one of four outcomes:

| `outcome` | Meaning |
|---|---|
| `not_requested` | The posture was `default`. Harn set nothing. |
| `applied` | At least one declared control was written onto this request; `applied` lists them. |
| `no_control_available` | The provider is researched and exposes no per-request control on this wire. **The strict posture was not achieved.** |
| `provider_unresearched` | No declaration exists for this provider yet. Nobody has checked; this is not a claim that it offers nothing. |

Read the outcome rather than inferring one from an unchanged request body —
all four look identical on the wire.

### Generating the per-provider table

The declarations are projected into the provider catalog, so the accurate table
comes from the binary rather than from prose that drifts:

```sh
harn provider catalog show > catalog.json
jq -r '.providers[] | select(.data_controls) | [.id, .data_controls.control_scope, .data_controls.retention_default, .data_controls.training_default] | @tsv' catalog.json
```

Each row carries `checked_on` and the `sources` URLs backing it. Endpoint-specific
declarations appear under `endpoint.regions.<region>.data_controls`. A provider
absent from the table is queued as unresearched at provider scope; its declared
regional endpoints may still have their own evidence.

### Changing the default

The strictest posture is deliberately **not** the runtime default: that is a
product decision for each embedder, and choosing it silently inside the runtime
is the same mistake as leaving a retention flag unset by omission. An embedder
that wants it everywhere sets it once in provider config:

```toml
[data_controls_policy]
default_posture = "strictest_available"
```

## Inference destination boundaries

An embedder may set `HARN_INFERENCE_BOUNDARY_JSON` in the trusted Harn process
launch environment. Its value is a closed JSON object with `reach` and
`allow_training_discounts`, for example
`{"reach":"local_only","allow_training_discounts":false}`. A call or agent
may supply the same typed `inference_boundary` option to narrow that ceiling;
workers inherit it and cannot widen it. Without a host ceiling or call option,
standalone Harn keeps its existing routing behavior. A malformed supplied
ceiling refuses activation before provider configuration seeding or accepting
server connections. CLI run and server launch capture that value once. New,
loaded, and forked sessions retain it even when their environment is isolated.
Ordinary child processes never receive the reserved variable; unrelated
environment values still follow the selected environment policy.

Library embedders set the typed `host_inference_boundary` field on
`AcpServerConfig` or `DispatchCoreConfig`; both constructors default to no host
ceiling. `InferenceBoundary::capture_process()` validates a process launch
value for that field. A session may also grant the variable with an
`in_process` audience. Its ceiling meets the trusted host ceiling and may
tighten it, never remove or widen it. Receipts record one effective host
exposure as `literal` and `in_process`, without its value.

`local_only` admits only cataloged local runtimes whose resolved endpoint is
loopback (`localhost`, `127.0.0.0/8`, or `::1`). A provider marked local with
a remote base URL is refused. An Ollama model counts as local only when Ollama's
model list holds exactly that model, names no `remote_host` for it, and the name
has no `cloud` tag. Harn reads the list before every model request, also when
another local provider points at an Ollama server. A model that isn't listed, or
a list that can't be read, is refused with
`inference_boundary.model_location_unknown`. So is a local server that times out
or fails when Harn asks whether it is Ollama, and a local route that a
managed-supply gateway reports. An admission preview makes no
request, so it can't answer this. A model that Ollama runs on another server
needs `any_hosted` with `allow_training_discounts`. Any other local server counts
by its address alone, and such a server can itself use other computers.

`hosted_open_weight` also admits hosted routes
whose model row explicitly declares `open_weight = true`; `any_hosted` admits
other hosted routes. Hosted routes still need a cataloged no-training default,
an applied per-request no-training control, or explicit permission for a
cataloged training route. A no-training ceiling selects the route's declared
training restriction even when the caller requests `default`. It doesn't add
retention restrictions; `strictest_available` still selects all declared controls.
Unknown training behavior without an applied training control is refused.
Native adapters can't credit controls they don't apply. Every allowed live call
includes the governing rule and the catalog
locality and open-weight declarations in its data-controls receipt.

### Account-dependent no-training terms

Some provider terms depend on settings Harn cannot read from the provider. The
admission preview reports the required account facts. For Gemini, billing must
be enabled and Contributor Tier sharing must be disabled. Confirm each setting
for the project associated with the selected API key; an unknown setting does
not establish no-training behavior. A confirmation is a user assertion, not a
provider verification, and must be replaced if the key or project settings change.

The trusted launcher can create a credential-bound record without putting the
key in command arguments:

```sh
harn provider attest-account --provider gemini --billing-enabled true --contributor-sharing-enabled false
```

The command resolves the selected credential and emits a record containing its
fingerprint, not the credential. The launcher supplies a JSON array of these
records through `HARN_PROVIDER_ACCOUNT_ATTESTATIONS_JSON` before `harn run`,
or installs them with `SessionEnvironment::with_host_account_attestations`.
Only a matching credential and verified route can use the confirmation; project
restrictions still apply. The runtime does not expose this launch input to the
script or ordinary child processes. A malformed launch input is refused.

## Provider resolution order

When you call `harness.llm.call()` or start an `agent_loop(harness, ...)`, Harn resolves the
provider in this order:

1. **Explicit option** — `harness.llm.call({provider: "openai", ...})` in your script
2. **Environment variable** — `HARN_LLM_PROVIDER`
3. **Inferred from model name** — e.g. `gpt-5.4-mini` → OpenAI, `claude-sonnet-5` → Anthropic
4. **Default** — `anthropic`
5. **Fallback** — if Anthropic key is missing, tries `ollama` then `local`

## API key resolution

Each provider defines an `auth_style` and one or more environment variables:

| Provider | Environment Variable(s) | Auth Style |
|----------|------------------------|------------|
| Anthropic | `ANTHROPIC_API_KEY` | header |
| OpenAI | `OPENAI_API_KEY` | bearer |
| OpenRouter | `OPENROUTER_API_KEY` | bearer |
| Vercel AI Gateway | `AI_GATEWAY_API_KEY`, `VERCEL_AI_GATEWAY_API_KEY` | bearer |
| HuggingFace | `HF_TOKEN`, `HUGGINGFACE_API_KEY` | bearer |
| Bedrock | AWS credential chain | SigV4 |
| Azure OpenAI | `AZURE_OPENAI_API_KEY`, `AZURE_OPENAI_AD_TOKEN` | api-key or bearer |
| Vertex AI | `VERTEX_AI_ACCESS_TOKEN`, `GOOGLE_APPLICATION_CREDENTIALS` | bearer |
| Ollama | (none) | none |
| Local | (none) | none |

A provider whose platform SDK reads credentials from further variables
declares them as `credential_env`. Bedrock declares `AWS_ACCESS_KEY_ID`,
`AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`, `AWS_SECURITY_TOKEN`,
`AWS_PROFILE`, and `AWS_CONTAINER_AUTHORIZATION_TOKEN`. Harn never requires
these names. Like `auth_env`, they are withheld from every child process a
session spawns. Catalog validation fails when a provider requires auth but
declares neither `auth_env` nor `credential_env`.

## Model selection

Set the model explicitly or via environment:

```harn
// In code
harness.llm.call("...", nil, {model: "claude-sonnet-5"})

// Or via environment
// export HARN_LLM_MODEL=gpt-5.4-mini
```

The `HARN_LLM_MODEL` environment variable sets the default model when none
is specified in the script.

### Model resolution guarantees

Harn resolves a model selector and its provider as one decision before a
provider call. A qualified selector such as `openai:gpt-6-sol` is a hard
provider constraint. Harn rejects it if the catalog assigns the model to a
different provider, if a separate `provider` option disagrees, or if a later
routing step changes the provider. It does not fall through to the default or
local provider.

Catalog ownership applies to Harn's built-in provider namespaces unless the
provider registry declares the `model_proxy` feature. A custom adapter, the
generic local OpenAI-compatible adapter, or a catalogued router may deliberately
serve an upstream model identity, while its selected adapter remains a hard
transport constraint. This keeps gateways and test adapters composable without
allowing `ollama:gpt-6-sol` or another contradictory namespace-owned selector
to escape to the wrong provider.

An explicit provider can name a private or newly released model that is not in
Harn's catalog, or proxy a catalogued upstream model:

```harn
harness.llm.call("...", nil, {
  provider: "my_proxy",
  model: "private-model-2026-08"
})
```

An unqualified name close to a known alias fails with the compiled catalog
version and suggested names. This catches alias drift while leaving explicit
provider-native IDs extensible.

Every provider-call request receipt records:

- `requested_model`
- `alias_chain`
- `resolved_provider`
- `resolved_model`
- `model_catalog_version`

The runtime compares that receipt identity with the transport route before
dispatch. A mismatch fails without making a provider request. Use
`std/llm/catalog.execution_contract` to inspect the same secret-free decision;
its `harn.llm.execution-contract/v2` record uses `catalog_version` for the
catalog field and also includes wire-model, tool-format, taxonomy, and validated
generation defaults.

### Serverless vs. dedicated routes

Each catalog row carries an `availability` field that distinguishes the
provider's serverless surface from routes that require a dedicated
endpoint:

| value | meaning |
|---|---|
| `serverless` | Reachable through the provider's normal API-key path. The default for cataloged rows. |
| `dedicated` | Listed by the provider but only callable once the caller has provisioned a dedicated endpoint (e.g. some Together `/v1/models` entries). Hosts must not auto-route to it. |
| `unknown` | Surfaced dynamically (e.g. from `/v1/models`) without a static claim from Harn or the user. |

Override the field in `harn.toml` overlays when shipping a provider
adapter for routes that need explicit provisioning:

```toml
[models."Qwen/Qwen3-Coder-Next-FP8"]
name = "Qwen3 Coder Next FP8 (dedicated)"
provider = "together"
context_window = 262144
availability = "dedicated"
```

A runtime call that hits a non-serverless Together route also classifies
as `model_unavailable` (not the generic `invalid_request`) so fallback
logic can route around the dedicated-only model.

## Rate limiting

Harn supports catalog-driven per-provider and per-model rate limiting. The
runtime enforces `rate_limits` metadata for requests per minute (`rpm`), total
tokens per minute (`tpm`), split input/output token buckets, and published route
concurrency before each provider call.

```bash
# Legacy provider RPM override.
export HARN_RATE_LIMIT_ANTHROPIC=60
export HARN_RATE_LIMIT_OPENAI=120

# Rich quota override for a paid or custom plan.
export HARN_RATE_LIMIT_MYPROVIDER_RPM=1000
export HARN_RATE_LIMIT_MYPROVIDER_TPM=1000000
```

Or in code:

```harn
harness.llm.rate_limit("anthropic", {rpm: 60, tpm: 250000})
const active = harness.llm.rate_limit("anthropic", {details: true})
```

The limiter uses a sliding-window budget and pauses before sending requests
that would exceed the configured request or token quota. Request and token
buckets are durable across Harn processes by default, using a SQLite state file
under Harn's runtime state root. Fleet runners that need every child process to
share one explicit file can set `HARN_LLM_RATE_LIMIT_STATE_PATH`; constrained
tests or embeddings can disable the durable layer with
`HARN_LLM_RATE_LIMIT_DURABLE=0`.

Agent sessions sharing that ledger are admitted fairly by
`rate_limit_consumer_id`, which defaults to `session_id`. Embedding hosts can
use a stable user or tenant id across otherwise independent sessions. Once a
route queues, Harn rotates capacity across consumers instead of letting one
busy consumer repeatedly take the next opening. A queued call emits a
structured `progress_reported` event and a
`harn.llm.rate_limit_queue.v1` observability receipt with its queue position,
expected wait, and that consumer's served/queued/rerouted counters. Calls older
than one quota window receive starvation priority.

`HARN_LLM_RATE_LIMIT_MAX_WAIT_MS` bounds one queue wait (30 seconds by
default). When `equivalent_failover` supplies another catalog-equivalent route,
reaching that threshold produces a typed `rate_limit` routing failure and
advances to the alternate; without an alternate, Harn preserves the bounded
wait behavior and attempts the configured provider.

## Troubleshooting

- **"No API key found"** — Check that the correct environment variable is
  set for your provider. Run `echo $ANTHROPIC_API_KEY` to verify.
- **Wrong provider selected** — Set `HARN_LLM_PROVIDER` explicitly to
  override automatic detection.
- **Rate limit errors** — Prefer fixing the provider/model catalog
  `rate_limits` entry for shared defaults. Use `HARN_RATE_LIMIT_<PROVIDER>_RPM`
  and `HARN_RATE_LIMIT_<PROVIDER>_TPM` only when your local key has a different
  paid/custom quota. `HARN_RATE_LIMIT_<PROVIDER>` remains a legacy RPM
  shorthand.
- **Debug message shapes** — Set `HARN_DEBUG_MESSAGE_SHAPES=1` to log
  the structure of messages sent to the LLM provider.
