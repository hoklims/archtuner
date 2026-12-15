# arch-protocol

Adaptateur MCP local du moteur d’architecture. La bibliothèque implémente le transport JSON-RPC 2.0 sur les entrées et sorties standard en Rust, avec `serde_json` pour la sérialisation. Un processus sert un projet sélectionné par l’hôte. Le serveur ne démarre aucun agent et ne prend aucune décision de refactorisation.

## Intégration dans le binaire

Le binaire appelle `arch_protocol::serve(backend)`, avec un `Arc<dyn arch_protocol::Backend>`. Le service implémente deux opérations.

- `call(name, args)` retourne les données métier sans enveloppe, ou une erreur `Fault { code, message, retryable }`. Les tâches longues retournent rapidement un identifiant. Le service reste responsable des droits, de l’idempotence, du journal, des réservations et des vérifications.
- `latest()` retourne rapidement le dernier numéro de séquence validé, ou zéro si le journal est vide. La boucle peut consulter cette valeur pendant un appel. Le service ne doit pas garder un verrou nécessaire à cette lecture pendant un calcul long.

La sortie standard appartient au protocole. Les journaux du processus et des sous-processus doivent utiliser un autre canal. Une seule boucle écrit, avec une ligne UTF-8 par message et vidage immédiat du tampon. Le lecteur et le travailleur du service possèdent chacun leur fil d’exécution. Les appels métier s’exécutent successivement dans l’ordre reçu.

## Deux profils distincts

La première requête valide fixe le profil du processus.

- [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) requiert sur chaque requête `params._meta` avec `io.modelcontextprotocol/protocolVersion` et `io.modelcontextprotocol/clientCapabilities`. Le serveur répond à `server/discover` et accepte aussi les appels directs. Les réponses finales comportent `resultType: "complete"`.
- [MCP 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) commence par `initialize`, puis `notifications/initialized`. Le serveur propose la révision 2025-11-25 pour cette négociation. Les résultats suivent le format historique.

Les deux profils exposent `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read` et `resources/templates/list`. Le serveur ne propose ni HTTP, ni extension Tasks, ni ressources privées dans la liste publique. Il s’agit du sous-ensemble utile au moteur local.

## Signaux et reprise

Le client moderne ouvre [subscriptions/listen](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions). Le serveur confirme le sous-ensemble retenu par `notifications/subscriptions/acknowledged`. Seule la ressource `arch://local/signals` génère des notifications. Le profil historique emploie `resources/subscribe` et `resources/unsubscribe`.

Tant qu’un abonnement au journal existe, la boucle compare la séquence toutes les 200 ms. Plusieurs changements peuvent déclencher une seule notification. Après confirmation, à chaque notification et après toute reconnexion, lire `arch_events` depuis le curseur enregistré, jusqu’à épuisement de `has_more`. Avancer ce curseur après enregistrement durable des événements. Dédupliquer les `event_id`. Un hôte dépourvu d’abonnements peut interroger le journal périodiquement.

`resources/read` appelle `arch_read`, vérifie la catégorie du résultat et renvoie la sérialisation de `artifact` dans `contents[0].text`. Le service contrôle l’accès aux ressources individuelles. Aucun chemin arbitraire n’est transmis au système de fichiers par l’adaptateur.

## Limites et contrôle

- `tools-list.json` est intégré au moment de la compilation. Le validateur couvre les types, choix, motifs, champs, constantes et bornes de ce catalogue précis. Il vérifie les entrées et les résultats métier. En cas d’évolution, mettre à jour le catalogue, le validateur et les tests ensemble.
- Les paramètres numériques du métier sont des entiers JSON décimaux sans fraction ni exposant. Les identifiants utilisent l’alphabet du contrat. Pour `arch_finish`, une soumission exige un identifiant de vérification et un abandon exige la valeur nulle.
- Une erreur d’entrée métier produit `isError: true`. Une enveloppe invalide, une méthode inconnue, un outil inconnu et une réponse du service hors contrat produisent des erreurs de protocole.
- Chaque ligne d’entrée est limitée à 256 Kio, délimiteur inclus. Au-delà, le lecteur ignore la fin de la ligne, rapporte une erreur de lecture JSON et reprend à la ligne suivante. Le nombre de lignes en attente est limité à 64. Le lecteur ralentit lorsque la file est pleine. Le nombre de flux simultanés est limité à 64.
- `notifications/cancelled` clôt le flux désigné, retire une requête en attente ou écarte la réponse d’une requête déjà en cours. L’interface synchrone ne peut interrompre un appel métier déjà engagé. Les opérations durables conservent leur état. À la fermeture de l’entrée, les requêtes déjà reçues sont traitées et les flux modernes encore actifs reçoivent un résultat de clôture.

## Validation locale

Depuis le dossier du crate, avec le cache Cargo disponible, exécuter `cargo test --offline` puis `cargo clippy --offline --all-targets -- -D warnings`. Les tests emploient un service d’essai en mémoire, vérifient les deux profils, l’attente sur une entrée bloquante, l’ordre de 180 appels, les annulations et les rejets de contrats. Les tests de bout en bout avec le vrai moteur relèvent du binaire hôte.
