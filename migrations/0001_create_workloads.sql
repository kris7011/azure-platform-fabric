CREATE TABLE workloads (
    name varchar(63) PRIMARY KEY CHECK (name COLLATE "C" ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    owner varchar(63) NOT NULL CHECK (owner COLLATE "C" ~ '^[a-z0-9]+(-[a-z0-9]+)*$')
);
