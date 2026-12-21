// Blockout as the updater (dg-update) and the packager (dg-dist) know
// it. Included by the app and by xtask. Installed copies look for these
// names: see "The contract with installed copies" in the dg-app-kit README
// before changing any of them.
dg_update::app_spec! {
    name: "blockout",
    env: "BLOCKOUT",
    bundle: "blockout.app",
    inno_app_id: "{AE72D172-F815-42C3-AC03-7F800098F031}",
}
