-- Role grants for the AI news digest tables (20260828010000 created them
-- without lane grants, so every runtime read/write failed with 42501).
-- Same shape as control_heartbeats (20260827210000): revoke PUBLIC, grant
-- each lane exactly what its handlers perform.

REVOKE ALL ON company_news_feed_policy FROM PUBLIC;
GRANT SELECT ON company_news_feed_policy TO hsm_company_readonly;
GRANT SELECT, INSERT, UPDATE ON company_news_feed_policy TO hsm_company_runtime;
GRANT SELECT ON company_news_feed_policy TO hsm_company_reconciler;
GRANT ALL ON company_news_feed_policy TO hsm_admin;

REVOKE ALL ON company_news_digests FROM PUBLIC;
GRANT SELECT ON company_news_digests TO hsm_company_readonly;
GRANT SELECT, INSERT ON company_news_digests TO hsm_company_runtime;
GRANT SELECT ON company_news_digests TO hsm_company_reconciler;
GRANT ALL ON company_news_digests TO hsm_admin;
