-- The Photos albums the account's server hid itself (Axion's hidden albums),
-- as they stood when the app last brought them in line with the gallery
-- configuration. A difference from this set tells a hide or show made on
-- the server from one made in the app.
CREATE TABLE server_hidden_albums (
    account TEXT NOT NULL,
    volume TEXT NOT NULL,
    node TEXT NOT NULL,
    PRIMARY KEY(account,volume,node)
) STRICT;
