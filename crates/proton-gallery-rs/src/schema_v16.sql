-- Photos whose location could not be read (a timeout, a failed download).
-- Places leaves each one alone until retry_at, so a few unreadable photos do
-- not make every visit to Places try them again. A new revision of the photo
-- is a new photo: the row only holds while the revision matches.
CREATE TABLE photo_location_failures (
    account TEXT NOT NULL,
    volume TEXT NOT NULL,
    node TEXT NOT NULL,
    revision TEXT,
    attempts INTEGER NOT NULL CHECK(attempts > 0),
    retry_at INTEGER NOT NULL,
    PRIMARY KEY(account,volume,node),
    FOREIGN KEY(account,volume,node) REFERENCES assets(account,volume,node) ON DELETE CASCADE
) STRICT;
