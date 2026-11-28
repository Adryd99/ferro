# ADR-0023: Scelta dell'adapter GPU e capacità richieste

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3

## Contesto

Il render deve funzionare con la GPU dell'utente (Windows, Vulkan o DX12), in headless e
senza GPU con lavapipe (design §1, §6), e le golden si producono solo con lavapipe forzato
dalle variabili `WGPU_BACKEND` e `WGPU_ADAPTER_NAME` (ADR-0008). L'helper di wgpu
`initialize_adapter_from_env_or_default` va in panic se `WGPU_ADAPTER_NAME` non corrisponde a
nessun adapter e, senza variabili, non preferisce la GPU ad alte prestazioni.

## Decisione

- **Istanza**: backend da `WGPU_BACKEND` (`Backends::from_env`), altrimenti
  `Backends::PRIMARY` (Vulkan, DX12, Metal: GL è escluso perché downlevel); flag e opzioni
  dei backend dalle variabili di wgpu (`InstanceFlags::with_env`,
  `BackendOptions::from_env_or_default`). Nessun display handle: il renderer è headless e la
  superficie, se c'è, la crea il chiamante dall'istanza.
- **Adapter**: prima i filtri, poi la preferenza.
  - Con `WGPU_ADAPTER_NAME` restano solo gli adapter il cui nome contiene il valore (senza
    distinzione di maiuscole); se nessuno corrisponde si restituisce un errore con l'elenco
    degli adapter disponibili. L'opzione `force_fallback_adapter` tiene solo gli adapter
    software (lavapipe, WARP).
  - Tra gli adapter rimasti decide la preferenza di potenza da `WGPU_POWER_PREF`, predefinita
    alte prestazioni, con l'ordine di wgpu (discreta, integrata, altro, virtuale, CPU); a
    parità, e con `WGPU_POWER_PREF=none`, vince il primo enumerato.
  - Diversamente dall'helper di wgpu, che prende il primo nome che corrisponde, un valore che
    corrisponde a più adapter non dipende dall'ordine di enumerazione: `radeon` su una macchina
    con una iGPU e una GPU discreta Radeon sceglie la discreta.
- **Device**: limiti predefiniti di WebGPU (`Limits::default()`): se l'adapter non li
  rispetta, errore con i limiti mancanti. Feature opzionali richieste quando l'adapter le ha:
  `TEXTURE_COMPRESSION_BC` (senza, il caricamento di texture BC fallisce con un errore chiaro)
  e `TIMESTAMP_QUERY` (tempi GPU per passata, altrimenti `null` nelle metriche).
- **Identità**: `AdapterInfo` (nome, backend, tipo, vendor, device, driver, driver_info) e le
  feature ottenute finiscono nel JSON di ogni cattura; `ferro_testkit` le usa per decidere se
  eseguire le golden (ADR-0008).
- **Test GPU**: senza un adapter utilizzabile scrivono `skipped <test>: <motivo>` direttamente
  sullo stderr del processo e passano. Non usano `println!`: libtest cattura l'output dei test
  superati e uno skip sembrerebbe un successo (come per i golden, ADR-0070). Con
  `FERRO_GPU_REQUIRE=1` uno skip diventa un fallimento; la variabile accetta `1`/`true`,
  `0`/`false` o il valore vuoto, ogni altro valore è un errore.

## Alternative considerate

- Usare direttamente `initialize_adapter_from_env_or_default`: panic con un nome sbagliato e
  nessuna preferenza per la GPU discreta.
- Richiedere i limiti dell'adapter invece di quelli predefiniti: il codice funzionerebbe sulla
  GPU dell'utente e non su lavapipe senza accorgersene.
- Includere GL tra i backend predefiniti: adapter downlevel con limiti diversi; resta
  disponibile con `WGPU_BACKEND=gl`.

## Conseguenze

- In WSL e in CI le variabili di ADR-0008 selezionano llvmpipe senza codice dedicato.
- I job CI con lavapipe impostano `FERRO_GPU_REQUIRE=1`, così un driver mancante fa fallire
  il job invece di farlo passare senza aver eseguito i test GPU.
- Su una macchina senza Vulkan né DX12 la CLI risponde con un errore che elenca gli adapter
  e suggerisce le variabili da impostare.
