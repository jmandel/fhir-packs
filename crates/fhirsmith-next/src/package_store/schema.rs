//! SQLite fragments shared by standalone package caches and composite leaves.
pub const META: &str =
    "CREATE TABLE meta (key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;";
pub const CS_HEADER: &str = "CREATE TABLE p_header (cs_idx INTEGER PRIMARY KEY,file TEXT NOT NULL,slot INTEGER NOT NULL,
  count INTEGER NOT NULL,resource TEXT NOT NULL,languages TEXT NOT NULL,declared TEXT NOT NULL,word_languages TEXT NOT NULL,
  dynamic_known INTEGER NOT NULL);
CREATE TABLE p_complete (file TEXT PRIMARY KEY) WITHOUT ROWID;";
pub const CS_BODY: &str = "CREATE TABLE p_source (cs_idx INTEGER PRIMARY KEY,json TEXT NOT NULL);
CREATE TABLE p_concept (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,nest INTEGER,code TEXT NOT NULL,
  active INTEGER NOT NULL,PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_node (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,json TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_parent (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,seq INTEGER NOT NULL,code TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord,seq)) WITHOUT ROWID;
CREATE TABLE p_child (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,seq INTEGER NOT NULL,code TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord,seq)) WITHOUT ROWID;
CREATE TABLE p_value (cs_idx INTEGER NOT NULL,name TEXT NOT NULL,value TEXT NOT NULL,ord INTEGER NOT NULL,derived INTEGER NOT NULL);
CREATE TABLE p_word (cs_idx INTEGER NOT NULL,lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
  PRIMARY KEY (cs_idx,lang,word)) WITHOUT ROWID;
CREATE TABLE p_code (cs_idx INTEGER NOT NULL,lc TEXT NOT NULL,ord INTEGER NOT NULL,
  PRIMARY KEY (cs_idx,lc,ord)) WITHOUT ROWID;
CREATE TABLE p_known (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,not_selectable TEXT,status TEXT,inactive INTEGER NOT NULL,
  deprecated INTEGER NOT NULL,PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_walk (cs_idx INTEGER PRIMARY KEY,value TEXT NOT NULL);";
pub const VS_HEADER: &str = "CREATE TABLE value_set(row INTEGER PRIMARY KEY, file TEXT NOT NULL,
  id TEXT,url TEXT,version TEXT,name TEXT,title TEXT,status TEXT,description TEXT,publisher TEXT,date TEXT,
  defined INTEGER NOT NULL,costly INTEGER NOT NULL,contains_at INTEGER,summary INTEGER NOT NULL,
  extra TEXT,imports TEXT,include_systems TEXT);";
pub const VS_BODY: &str = "CREATE TABLE value_set_body(row INTEGER PRIMARY KEY, metadata TEXT NOT NULL, definition TEXT);";
pub const CS_INDEXES: &str = "CREATE INDEX p_value_name ON p_value(cs_idx,name,value,derived,ord);
CREATE INDEX p_word_stem ON p_word(cs_idx,lang,stem);";
