# Offline EN resources for BookForge

The two binary tables are unmodified copies from [voice-extractor at eb745af](https://github.com/quesurifn/voice-extractor/tree/eb745af927abdaae1b33cc0ec5c706adf8d3bb8f/data). See ATTRIBUTION.md for the research citations and the individual terms, VOICE-LICENSE.txt for the upstream repository and vader-license.txt for VADER. BookForge reads the first five normative measures and the first fourteen register projections. The remaining columns are unused. These are lexical associations for English.

- [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) for the Brysbaert, Warriner and Glasgow norms as attributed upstream.
- [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) for the UDS-Time data underlying the unused event-duration projection. The upstream register table is provided intact under the same share-alike terms for that data.
- [Model2Vec model card](https://huggingface.co/minishlab/potion-base-8M) for the projection source.
- [yake-next at 34dc1b0](https://github.com/quesurifn/yake-next/tree/34dc1b0995300e0ab4d5c26507f9f2ec0eb9a244/src) for the frequency, sentence-spread and local-context statistics. The upstream MIT notice in VOICE-LICENSE.txt is identical for these two repositories. No upstream classifier or remote runtime is used.

The other two resources are new BookForge outputs from scripts/semantic_train.py. The frequencies count English documents. The regression parameters describe paired editions. No paragraph pairs or sentences are included.