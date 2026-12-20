# Spike 1: the meeting record

Date: 2026-12-19. Code: `spikes/meeting-record`. Crate: `pkarr` 9.0.0. One Windows computer, one network.

## Question

Can an owner who has only the 24 words find the mesh, with no leader and no account?

## Answer

Yes. But the first design had a fault that a lost device could use. The design now has numbered keys.

## Results

| Test | n0 DNS | BitTorrent DHT |
|---|---|---|
| Write | 0.6 s | 3.2 to 5.2 s, on 29 to 100 nodes |
| Read in a new process, with only the 24 words | 0.6 to 0.7 s | 2.8 to 3.4 s |
| Maximum size | 20 dial IDs (993 bytes of DNS data) | 20 dial IDs |
| 20 writes, one after the other | 3.2 s, no refusal | 42.4 s, no refusal |
| Two writers with the same time value | One record wins. 6 of 6 reads gave the same one. | The same |
| An old record after a new one | The new record stays | The new record stays |
| **A record with a date 10 years in the future** | **It blocks all correct writes** | **It blocks all correct writes** |
| Other words | Not found | Not found |
| Read 32 numbered keys at the same time | 0.8 s | 4.9 s |

n0 DNS did not copy the record to the DHT. So mush must write to both.

A successful write does not show that the record is in use. Both services sometimes answered "OK" to an old record and then kept the new one. So `mushd` must read the record after it writes it.

## The fault, and the correction

Each member needs the signing key of the record, because each member can write it. A lost device also has that key. It can write one record with a date far in the future. After that, the services refuse each correct record.

The correction is a list of numbered meeting keys. See section 5.1 of `ARCHITECTURE.md`. The test blocked key 4 and then wrote a correct record with key 5. A reader with only the 24 words found the correct record on both services.

## Not tested

- How long each service keeps a record that nobody writes again. The longest check was 12.75 hours (2026-12-20, 18:15 UTC), and both records were still there. The test keys are in `spikes/meeting-record/keep/`, for a later check.
- The real rate limits. The test sent only 20 writes, so that it did not load the public services.
- Writes from two different networks.
- A network that blocks UDP. The DHT does not work there.

A first DHT run gave 20 to 41 s. The cause was a test setting (a limit of 20 s for each peer). The table shows the default setting, 2 s.
