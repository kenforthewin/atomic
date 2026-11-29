-- Migration 023 — move managed accounts off retired agentic models.
--
-- The curated agentic catalogue (`crate::curated_models::AGENTIC_MODELS`) was
-- refreshed on 2026-11-29: each retired id has a direct successor from the
-- same vendor at the same or a lower price. Curation is enforced on writes
-- only, so an account already on a retired id would keep running on it while
-- its picker no longer offered it — it could neither see nor reselect what it
-- was using. This moves every such account to the successor.
--
--   openai/gpt-5-mini          -> openai/gpt-6-luna            (signup default)
--   anthropic/claude-sonnet-5  -> anthropic/claude-sonnet-5.5
--   openai/gpt-5.6-terra       -> openai/gpt-6.1-terra
--   z-ai/glm-5.2               -> z-ai/glm-5.3
--
-- Scope: **managed rows only.** A BYOK row's models are the user's own choice
-- on the user's own bill; the catalogue does not govern them.
--
-- Each moved account's `provider_generation` is bumped in the same statement
-- (migration 005): a running pod's cached ProviderConfig was built from the
-- old model, and the generation mismatch is what makes it refresh on the
-- account's next request instead of serving the retired model until eviction.
-- The circuit-breaker pause is deliberately left alone — unlike a user's
-- model change, this is not the account's recovery action, and a pause for
-- exhausted credits is no less true on the successor.
--
-- Idempotent: once applied no managed row names a retired id, so a re-run
-- matches nothing and bumps nothing.

WITH successor (retired_id, successor_id) AS (
    VALUES
        ('openai/gpt-5-mini',         'openai/gpt-6-luna'),
        ('anthropic/claude-sonnet-5', 'anthropic/claude-sonnet-5.5'),
        ('openai/gpt-5.6-terra',      'openai/gpt-6.1-terra'),
        ('z-ai/glm-5.2',              'z-ai/glm-5.3')
),
moved AS (
    UPDATE provider_credentials AS pc
       SET model_config = jsonb_set(pc.model_config, '{llm_model}', to_jsonb(s.successor_id))
      FROM successor AS s
     WHERE pc.origin = 'managed'
       AND pc.model_config->>'llm_model' = s.retired_id
    RETURNING pc.account_id
)
UPDATE accounts
   SET provider_generation = provider_generation + 1
 WHERE id IN (SELECT account_id FROM moved);

-- Record this migration in the version table (the runner reads MAX(version)).
INSERT INTO schema_version (version) VALUES (23);
