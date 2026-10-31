# Vendored timeline schema (read-only copy)

`delta-capture.mariadb.sql` is a byte copy of
`PODS/POD.THICK/NODE.BareMetal/SRC/Core/DATABASE:schema:SQL/schema/delta-capture.mariadb.sql`,
the DDL NODE.BareMetal owns. It is here so that `cargo test` — in the monorepo, in a
standalone clone and in the image's build context (`SRC/` alone) — can check that every column
`src/mariadb.rs` writes exists (`every_column_written_exists_in_the_schema`).

Do not edit it here. When the owner changes the schema, re-copy it; in the monorepo
`the_vendored_schema_is_the_owners` fails until you do.
