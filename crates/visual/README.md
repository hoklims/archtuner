# arch-visual

Cette bibliothèque Rust convertit un graphe de modules Code Analysis v1 en diagramme Archify v1 et en page HTML autonome. Elle ne modifie aucun fichier et n’exécute aucun code du dépôt analysé. Le programme hôte prend en charge les entrées et les sorties.

## API

- `validate(&Value)` vérifie la forme du graphe, les champs autorisés, les références, les degrés et l’instabilité. Les entiers sont des nombres JSON non signés dans la plage Rust correspondante. Un graphe vide peut être valide à l’entrée. Le rendu le refuse car Archify exige au moins un composant.
- `render(&Value, Option<&Value>)` renvoie le document Archify observé et la page. Pour ajouter une cible, fournir un second graphe Code Analysis de même format.
- `render_pair(&Value, &Value)` renvoie dans l’ordre les documents observé et cible puis la page comparative. Les erreurs des trois fonctions sont des chaînes de diagnostic.

Les identifiants visuels préfixent chaque identifiant source par `m_` afin de conserver les identifiants numériques. Un composant reçoit le type visuel générique `backend`. Cette convention ne préjuge pas de sa responsabilité métier. Les deux états partagent leurs coordonnées pour une même paire de graphes. Le placement se calcule sur leur union par colonnes topologiques avec un repli sur une grille. Les masques opaques précèdent les fonds des composants et les flèches passent derrière les boîtes. Les traits de graphes denses peuvent se superposer.

## Lecture du rapport

Utiliser la molette ou les boutons de zoom, faire glisser le fond et sélectionner les modules au pointeur ou au clavier. Le panneau liste les voisins représentés avec le poids et jusqu’à cinq témoins par paire. La recherche porte sur les modules visibles. Les filtres distinguent le voisinage, les consommateurs transitifs, les cycles et les écarts. Les exports SVG et JSON correspondent à la version active. Le SVG reprend les surlignages et rétablit le cadrage complet.

Une arête va du consommateur vers la dépendance. Pour les degrés, chaque couple compte une fois, hors boucles locales. L’instabilité vaut le degré sortant divisé par la somme des deux degrés. La tolérance de 0,005 admet les valeurs arrondies au centième. Un module sans voisin distinct doit déclarer `null`. Les cycles sont détectés sur le graphe complet par composantes fortement connexes et incluent les boucles sur soi. L’impact dénombre les consommateurs distincts directs et transitifs sans inclure le module lui-même.

Les mesures et les écarts portent sur les graphes complets. La sélection visuelle privilégie les écarts, puis les cycles et les degrés élevés. Elle retient au plus 24 identifiants communs aux deux vues réunies et 54 couples par vue. Un module conservant son identifiant et changeant de chemin est signalé comme déplacé. Chaque lien est comparé par le multiensemble des poids et catégories. Une modification des seuls numéros de ligne ne change pas cette comparaison. Un avertissement signale des noms de dépôt, des rôles exclus ou des règles de regroupement différents.

Le rapport repose sur des données fournies par l’hôte. Il ne prouve ni l’identité d’une révision ni l’exhaustivité de l’extraction. Il ne doit pas servir à lui seul à approuver un changement. Les chemins et indices de provenance figurent dans la page. La conserver dans le périmètre de diffusion du dépôt. Les valeurs sont échappées à la génération du SVG et du bloc JSON. Les interactions ne chargent aucune ressource externe.

## Origines et licences

Le format architecture, les conventions géométriques, les masques et les thèmes sont adaptés de [tt-a1i / Archify 2.6.0](https://github.com/tt-a1i/archify/tree/v2.6.0), issu du travail de [Cocoon AI](https://github.com/Cocoon-AI/architecture-diagram-generator). Voir [licence MIT](licences/Archify-MIT.txt). Le format des entrées suit [Archify Code Analysis](https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/schemas/module-graph.schema.json), crédité à theshyfan et tt-a1i. Voir [licence du module](licences/Code-Analysis-MIT.txt) et [notice](licences/Code-Analysis-NOTICE.txt). Le rendu est assuré par Rust, les commandes interactives par JavaScript embarqué.

## Contrôles locaux

Depuis ce dossier, exécuter `cargo test --offline`. Les tests couvrent les doublons, les cycles, les divergences de mesures, les données mal formées, les injections, la comparaison et les limites de projection. Ils ne pilotent pas le navigateur.
