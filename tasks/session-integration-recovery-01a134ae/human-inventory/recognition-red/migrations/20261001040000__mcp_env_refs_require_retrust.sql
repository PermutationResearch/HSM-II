-- MCP connector trust now binds env_refs.
--
-- A connector's env_refs name host environment variables its child process
-- receives. Until now the trusted source digest covered only the command,
-- arguments, transport and endpoint, so a person could trust a connector
-- without its env_refs being part of what they approved. New registrations
-- include env_refs in the digest. Connectors that were trusted with env_refs
-- under the old digest return to 'untrusted' so a person reviews and trusts
-- them once more; nothing else about the row changes. Connectors without
-- env_refs keep their trust and digest.

UPDATE company_mcp_connectors
   SET trust_state = 'untrusted',
       trusted_by = NULL,
       trusted_at = NULL,
       connection_state = 'installed',
       connected_at = NULL,
       updated_at = now()
 WHERE trust_state = 'trusted'
   AND cardinality(env_refs) > 0;
