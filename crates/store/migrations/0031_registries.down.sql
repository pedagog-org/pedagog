-- Revert 0031: enabled registries are forgotten. Their interfaces' objects in
-- pedagog-registries stay until deleted by hand (an older jobs doesn't know them).
DROP TABLE registries;
