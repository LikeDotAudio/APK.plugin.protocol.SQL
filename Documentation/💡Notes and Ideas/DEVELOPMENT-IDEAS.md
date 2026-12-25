# Development ideas in PLUGIN.SQL

← [Notes and Ideas](INDEX.md) · [Wiki home](../README.md) · [Repo README](../../README.md)

These are directions that the code and its history show. This page holds no to-do list. Roadmap items live only in the monorepo `roadmap.htm`.

## Pure engine, thin writer

`DeltaEngine` has no IO. `mariadb.rs` alone knows that a database exists. A second writer could sit beside it, and `WRITERS` names the ones that exist.

## Three mirrors

The schema owner keeps MariaDB, PostgreSQL and SQL Server DDL equal. The listener mints the identity so that the captures can be compared.

## A gap is a fact

The heartbeat on the session row lets a reader separate "quiet bench" from "not watching".

*Part of APK.audio. MIT Licence.*
