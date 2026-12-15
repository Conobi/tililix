-- Raw observations. Classification runs at read time, so a rule change also recounts the past.
CREATE TABLE github_snapshot (day TEXT NOT NULL, tag TEXT NOT NULL, asset TEXT NOT NULL,
                              downloads INTEGER NOT NULL, PRIMARY KEY (day, asset));
CREATE TABLE repo_daily (day TEXT NOT NULL, path TEXT NOT NULL, user_agent TEXT NOT NULL,
                         status INTEGER NOT NULL, requests INTEGER NOT NULL,
                         sample_interval REAL NOT NULL, PRIMARY KEY (day, path, user_agent, status));
-- Keys: github_at, repo_through_day.
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
