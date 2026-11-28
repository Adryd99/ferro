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
- **Adapter**: con `WGPU_ADAPTER_NAME` si sceglie il primo adapter il cui nome contiene il
  valore (senza distinzione di maiuscole), come l'helper di wgpu, ma se nessuno corrisponde si
  restituisce un errore con l'elenco degli adapter disponibili. Altrimenti preferenza di
  potenza da `WGPU_POWER_PREF`, predefinita alte prestazioni, con l'ordine di wgpu (discreta,
  integrata, altro, virtuale, CPU). L'opzione `force_fallback_adapter` tiene solo gli adapter
  software (lavapipe, WARP).
- **Device**: limiti predefiniti di WebGPU (`Limits::default()`): se l'adapter non li
  rispetta, errore con i limiti mancanti. Feature opzionali richieste quando l'adapter le ha:
  `TEXTURE_COMPRESSION_BC` (senza, il caricamento di texture BC fallisce con un errore chiaro)
  e `TIMESTAMP_QUERY` (tempi GPU per passata, altrimenti `null` nelle metriche).
- **Identità**: `AdapterInfo` (nome, backend, tipo, vendor, device, driver, driver_info) e le
  feature ottenute finiscono nel JSON di ogni cattura; `ferro_testkit` le usa per decidere se
  eseguire le golden (ADR-0008).
- **Test GPU**: senza un adapter utilizzabile stampano una riga `skipped: ...` e passano.

## Alternative considerate

- Usare direttamente `initialize_adapter_from_env_or_default`: panic con un nome sbagliato e
  nessuna preferenza per la GPU discreta.
- Richiedere i limiti dell'adapter invece di quelli predefiniti: il codice funzionerebbe sulla
  GPU dell'utente e non su lavapipe senza accorgersene.
- Includere GL tra i backend predefiniti: adapter downlevel con limiti diversi; resta
  disponibile con `WGPU_BACKEND=gl`.

## Conseguenze

- In WSL e in CI le variabili di ADR-0008 selezionano llvmpipe senza codice dedicato.
- Su una macchina senza Vulkan né DX12 la CLI risponde con un errore che elenca gli adapter
  e suggerisce le variabili da impostare.
