import { useId, useMemo, useState } from 'react';
import type { FormEvent } from 'react';
import { SegmentedControl } from '../ui/SegmentedControl';
import { Field } from '../ui/Field';
import { Select } from '../ui/Select';
import { PasswordField } from '../ui/PasswordField';
import { Button } from '../ui/Button';
import { Banner } from '../ui/Banner';
import { ApiError, saveByokProvider, updateModels } from '../../lib/api';
import type {
  ByokModelConfig,
  ByokProvider,
  ModelCatalogue,
  ProviderWriteResult,
} from '../../lib/api';

/** The account's active bring-your-own-key row: its provider and stored
 * model config. Never the key. */
export interface StoredByok {
  provider: ByokProvider;
  config: ByokModelConfig;
}

interface ByokFormProps {
  /** The active BYOK row, or `null` while the account runs on the managed
   * provider. The form opens on it, and a save that leaves the key blank edits
   * its models in place. */
  stored: StoredByok | null;
  /** The server's model catalogue — drives the pickers and, crucially, names
   * the *actual* defaults a blank field falls back to. */
  catalogue: ModelCatalogue;
  /** Called with the server's success result (carries any re-embed warning) so
   * the parent can refresh status and surface the warning. */
  onSaved: (result: ProviderWriteResult) => void;
}

/**
 * The bring-your-own-key entry/rotation form. Mirrors the product app's
 * `AIProviderStep` structure — provider choice, key, model config — against the
 * cloud `PUT /api/account/provider` route, re-themed to the website's light
 * palette.
 *
 * Two contracts this form upholds:
 *
 * - **The stored key is never shown.** This form only ever holds a *new* key
 *   the user is typing; it has no field that could render an existing secret.
 *   Rotation is just submitting a new key.
 * - **Changing models does not need the key again.** With a key stored, a
 *   blank key field means "keep it": the save goes to
 *   `PUT /api/account/provider/models`, which rewrites the active row's model
 *   config and leaves its key alone. That holds only while the key keeps going
 *   where it was validated — a different provider or base URL requires a key,
 *   so a stored secret is never pointed at an endpoint it was not checked
 *   against.
 * - **Validation is server-side.** The key is verified against the provider
 *   before anything is stored; on failure the server's message is surfaced
 *   verbatim and nothing is saved. Submit is disabled until the form is
 *   minimally valid (a key where one is required, and a base URL for
 *   OpenAI-compatible) and would change something, so the obvious mistakes
 *   never round-trip.
 *
 * # Why the model fields differ by provider
 *
 * **OpenRouter's are optional and picked from a list.** Blank means
 * atomic-core's defaults, which the catalogue names explicitly — the option
 * reads "Provider default — Qwen3 Embedding 8B" rather than leaving the user to
 * guess. The embedding options are pre-filtered server-side to the pinned
 * vector width, so an unservable choice is not merely rejected on save, it is
 * unofferable.
 *
 * **OpenAI-compatible's are required.** That provider has *no* default model
 * ids (`ProviderConfig` leaves both empty), so a blank field is not "use the
 * default" — it sends an empty model id to the endpoint and validation comes
 * back as an opaque "the provider rejected the request". Requiring them turns
 * that dead end into an obvious unfilled field.
 *
 * The LLM field stays free-form for both, offering suggestions via a
 * `datalist`: BYOK spends the user's own money and the server deliberately does
 * not curate their model choice, so a hard dropdown would remove a freedom the
 * product intends to grant.
 */
export function ByokForm({ stored, catalogue, onSaved }: ByokFormProps) {
  const [provider, setProvider] = useState<ByokProvider>(stored?.provider ?? 'openrouter');
  const [apiKey, setApiKey] = useState('');
  const [fields, setFields] = useState(() => fieldsFor(provider, stored));
  const { embeddingModel, llmModel, baseUrl } = fields;
  const setField = (field: keyof ModelFields) => (value: string) =>
    setFields((current) => ({ ...current, [field]: value }));
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const llmSuggestionsId = useId();

  const isOpenRouter = provider === 'openrouter';
  // The default is the picker's first option; listing it again under its own
  // name would be two entries doing one thing.
  const embeddingChoices = useMemo(
    () =>
      catalogue.openrouter_embedding_models.filter(
        (model) => model.id !== catalogue.default_embedding_model,
      ),
    [catalogue],
  );

  /** The catalogue's human name for the id a blank OpenRouter field falls back
   * to, so the "use the default" option can say which model that is. */
  const defaultEmbeddingLabel = useMemo(() => {
    const match = catalogue.openrouter_embedding_models.find(
      (m) => m.id === catalogue.default_embedding_model,
    );
    return match?.name ?? catalogue.default_embedding_model;
  }, [catalogue]);

  // OpenAI-compatible needs a base URL to function (the server errors without
  // one); OpenRouter has a sensible default.
  const baseUrlOk = isOpenRouter || baseUrl.trim().length > 0;
  // OpenAI-compatible has no default model ids, so blanks would save a config
  // that cannot embed or generate (doc comment above).
  const modelsOk = isOpenRouter || (embeddingModel.trim().length > 0 && llmModel.trim().length > 0);

  const modelConfig = useMemo(() => toModelConfig(provider, fields, stored), [provider, fields, stored]);

  const keyTyped = apiKey.trim().length > 0;
  // The stored key can be kept only while it keeps going where it was
  // validated: same provider, same base URL.
  const keepsEndpoint =
    stored?.provider === provider &&
    modelConfig[BASE_URL_KEY[provider]] === stored.config[BASE_URL_KEY[provider]];
  // Without a new key the save rewrites the active row's models and leaves
  // its key alone — so it needs a model change to make.
  const savesModelsOnly = keepsEndpoint && !keyTyped;
  const modelsChanged = keepsEndpoint && !sameModelConfig(modelConfig, stored.config);
  const valid = (keyTyped || modelsChanged) && baseUrlOk && modelsOk && !submitting;

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!valid) return;
    setError(null);
    setSubmitting(true);
    try {
      const result = savesModelsOnly
        ? await updateModels({ ...modelConfig })
        : await saveByokProvider({ provider, api_key: apiKey.trim(), model_config: modelConfig });
      // Clear the typed key from memory on success.
      setApiKey('');
      onSaved(result);
    } catch (err) {
      if (err instanceof ApiError) {
        // The provider's validation error is surfaced verbatim (the server
        // scrubs the key from it before sending); a dimension mismatch carries
        // its own structured message.
        setError(err.message);
      } else {
        setError('Something went wrong saving your provider. Please try again.');
      }
    } finally {
      // Always re-enable the form. The parent reloads status in place (it bumps
      // a nonce — this same instance stays mounted), so without this the button
      // would be stuck spinning and every field disabled after a *successful*
      // save. The parent surfaces the "Saved" affordance; here we just return
      // to an idle, usable state.
      setSubmitting(false);
    }
  }

  return (
    <form onSubmit={handleSubmit} noValidate className="space-y-5">
      <SegmentedControl<ByokProvider>
        label="Provider"
        value={provider}
        onChange={(v) => {
          setProvider(v);
          setError(null);
          // Model ids and base URLs are provider-specific, so a value carried
          // across the switch is always wrong. Start over from what is stored
          // for the chosen provider — blank unless it is the active one.
          setFields(fieldsFor(v, stored));
        }}
        disabled={submitting}
        segments={[
          {
            value: 'openrouter',
            label: 'OpenRouter',
            description: 'One key, hundreds of models. The simplest option.',
          },
          {
            value: 'openai_compat',
            label: 'OpenAI-compatible',
            description: 'Any OpenAI-style endpoint — local models, gateways.',
          },
        ]}
      />

      {error && (
        <Banner tone="error" title="Couldn’t save your provider">
          {error}
        </Banner>
      )}

      {!isOpenRouter && (
        <Field
          label="Base URL"
          type="url"
          inputMode="url"
          placeholder="https://your-endpoint.example/v1"
          value={baseUrl}
          onChange={(e) => setField('baseUrl')(e.target.value)}
          disabled={submitting}
          required
          help="The OpenAI-compatible API endpoint your key authenticates against."
        />
      )}

      <PasswordField
        label={stored ? 'New API key' : 'API key'}
        placeholder={isOpenRouter ? 'sk-or-…' : 'sk-…'}
        value={apiKey}
        onChange={(e) => {
          setApiKey(e.target.value);
          if (error) setError(null);
        }}
        disabled={submitting}
        required={!keepsEndpoint}
        help={
          keepsEndpoint
            ? 'Leave blank to keep your current key. Entering a new one replaces it; the current key is never shown.'
            : stored
              ? 'A different provider or endpoint needs its own key. Validated before it’s stored.'
              : isOpenRouter
                ? 'Get a key at openrouter.ai/keys. Validated before it’s stored.'
                : 'Validated against your endpoint before it’s stored.'
        }
      />

      <div className="rounded-xl border border-border-light bg-bg-secondary/50 p-4">
        <p className="text-sm font-medium text-text-primary">
          {isOpenRouter ? 'Models (optional)' : 'Models'}
        </p>
        <p className="mt-0.5 text-xs text-text-muted">
          {isOpenRouter ? (
            <>
              Leave either blank to use Atomic’s default. Embedding choices are
              limited to models producing {catalogue.embedding_dimension}-dimensional
              vectors — the width your knowledge base is stored at.
            </>
          ) : (
            <>
              Your endpoint has no defaults, so name the models it serves. The
              embedding model must produce {catalogue.embedding_dimension}-dimensional
              vectors — any other width is rejected.
            </>
          )}
        </p>
        <div className="mt-4 grid gap-4 sm:grid-cols-2">
          {isOpenRouter ? (
            <Select
              label="Embedding model"
              value={embeddingModel}
              onChange={(e) => setField('embeddingModel')(e.target.value)}
              disabled={submitting}
              options={[
                { value: '', label: `Atomic’s default — ${defaultEmbeddingLabel}` },
                ...embeddingChoices.map((model) => ({ value: model.id, label: model.name })),
                // A stored id the catalogue does not list (or the default,
                // stored by name) still has to be an option, or the control
                // would render blank while submitting it.
                ...(embeddingModel && !embeddingChoices.some((m) => m.id === embeddingModel)
                  ? [{ value: embeddingModel, label: embeddingModel }]
                  : []),
              ]}
              // Unconditional: a cloud account always arrives here with an
              // existing corpus (it starts on the managed key), so switching
              // away from the default strands those vectors in another space
              // whether or not a BYOK key is already stored.
              help="Changing this degrades search until existing atoms are re-embedded."
            />
          ) : (
            <Field
              label="Embedding model"
              placeholder="text-embedding-3-small"
              value={embeddingModel}
              onChange={(e) => setField('embeddingModel')(e.target.value)}
              disabled={submitting}
              required
            />
          )}
          <Field
            label="LLM model"
            list={llmSuggestionsId}
            placeholder={isOpenRouter ? catalogue.default_llm_model : 'your-llm'}
            value={llmModel}
            onChange={(e) => setField('llmModel')(e.target.value)}
            disabled={submitting}
            required={!isOpenRouter}
            help="Powers wiki synthesis, chat, and reports. Any model your key can reach."
          />
          {/* Suggestions, not a whitelist — the server does not curate BYOK
              model choice, so anything typed is accepted. */}
          <datalist id={llmSuggestionsId}>
            {catalogue.suggested_llm_models.map((id) => (
              <option key={id} value={id} />
            ))}
          </datalist>
        </div>
        {isOpenRouter && (
          <p className="mt-3 text-xs text-text-muted">
            Auto-tagging runs on{' '}
            <span className="font-mono">{catalogue.default_tagging_model}</span> — a
            fast, low-cost utility model, not configurable here.
          </p>
        )}
      </div>

      <div className="flex items-center gap-3">
        <Button type="submit" disabled={!valid} loading={submitting}>
          {savesModelsOnly
            ? submitting
              ? 'Saving…'
              : 'Save models'
            : submitting
              ? 'Validating…'
              : stored
                ? 'Replace key'
                : 'Save & validate'}
        </Button>
        <p className="text-sm text-text-muted">
          {savesModelsOnly
            ? 'Your stored key stays as it is.'
            : 'We’ll verify the key with the provider before storing it.'}
        </p>
      </div>
    </form>
  );
}

/** The form's editable model settings, as typed. */
interface ModelFields {
  embeddingModel: string;
  llmModel: string;
  baseUrl: string;
}

/** Where each provider keeps its base URL in `model_config`. */
const BASE_URL_KEY = {
  openrouter: 'openrouter_base_url',
  openai_compat: 'openai_compat_base_url',
} as const satisfies Record<ByokProvider, keyof ByokModelConfig>;

/** The stored config as it applies to `provider` — empty unless that is the
 * active row's provider, since nothing is stored for the other one. */
function storedConfigFor(provider: ByokProvider, stored: StoredByok | null): ByokModelConfig {
  return stored?.provider === provider ? stored.config : {};
}

/** The fields the form opens on for `provider`. */
function fieldsFor(provider: ByokProvider, stored: StoredByok | null): ModelFields {
  const config = storedConfigFor(provider, stored);
  return {
    embeddingModel: config.embedding_model ?? '',
    llmModel: config.llm_model ?? '',
    baseUrl: config[BASE_URL_KEY[provider]] ?? '',
  };
}

/**
 * The `model_config` a save submits. Blank fields are omitted so the server
 * applies its defaults. Both write routes replace a BYOK row's config
 * wholesale, so a stored dimension override — which this form has no field
 * for — is carried through rather than silently dropped.
 */
function toModelConfig(
  provider: ByokProvider,
  fields: ModelFields,
  stored: StoredByok | null,
): ByokModelConfig {
  const config: ByokModelConfig = {};
  const embeddingModel = fields.embeddingModel.trim();
  const llmModel = fields.llmModel.trim();
  const baseUrl = fields.baseUrl.trim();
  if (embeddingModel) config.embedding_model = embeddingModel;
  if (llmModel) config.llm_model = llmModel;
  if (baseUrl) config[BASE_URL_KEY[provider]] = baseUrl;
  const dimension = storedConfigFor(provider, stored).embedding_dimension;
  if (dimension !== undefined) config.embedding_dimension = dimension;
  return config;
}

const MODEL_CONFIG_KEYS = [
  'embedding_model',
  'llm_model',
  'openrouter_base_url',
  'openai_compat_base_url',
  'embedding_dimension',
] as const satisfies readonly (keyof ByokModelConfig)[];

function sameModelConfig(a: ByokModelConfig, b: ByokModelConfig): boolean {
  return MODEL_CONFIG_KEYS.every((key) => a[key] === b[key]);
}
