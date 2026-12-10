DO $$
BEGIN
  IF to_regclass('public.gateway_llm_exchange') IS NOT NULL THEN
    ALTER TABLE public.gateway_llm_exchange DROP COLUMN IF EXISTS truncated;
  END IF;
END $$;
