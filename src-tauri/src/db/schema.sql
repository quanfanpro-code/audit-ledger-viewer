CREATE TABLE config(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE templates(sig TEXT PRIMARY KEY,mapping TEXT NOT NULL);
CREATE TABLE sources(id INTEGER PRIMARY KEY,file TEXT,sheet TEXT,sig TEXT,card TEXT,raw BLOB,created TEXT DEFAULT CURRENT_TIMESTAMP);
-- 第二版旧表，第四版通过原始期间.sql 升级。旧表的 p 保留原始期间，例如 202613。firstp 表示发生额起点，cover 表示余额已含的最后一期，0 表示待核。
CREATE TABLE entries(
 id INTEGER PRIMARY KEY AUTOINCREMENT,k TEXT,p INTEGER,firstp INTEGER,cover INTEGER,
 day TEXT,word TEXT,no TEXT,v TEXT,code TEXT,name TEXT,memo TEXT,
 dr INTEGER,cr INTEGER,opening INTEGER,closing INTEGER,
 dims TEXT,main TEXT,party TEXT,qty TEXT,unit TEXT,price TEXT,fx TEXT,enabled TEXT,
 src INTEGER,line INTEGER,link INTEGER,extra TEXT DEFAULT '',ref TEXT);
CREATE INDEX period ON entries(k,p,code);
CREATE INDEX by_code ON entries(k,code,p,day);
CREATE INDEX voucher ON entries(v,k);
CREATE INDEX by_link ON entries(link) WHERE link IS NOT NULL;
CREATE TABLE marks(kind TEXT,key TEXT,summary TEXT,PRIMARY KEY(kind,key));
CREATE TABLE pending(kind TEXT,summary TEXT,reason TEXT);
CREATE TABLE issues(p INTEGER,item TEXT,result TEXT,code TEXT,v TEXT,src INTEGER,line INTEGER);
CREATE TABLE history(id INTEGER PRIMARY KEY,summary TEXT);
UPDATE schema_version SET version=2;
