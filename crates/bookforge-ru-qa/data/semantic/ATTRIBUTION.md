# Psycholinguistic Norm Dataset Attributions

`data/psycholinguistic_norms.bin.gz` merges four peer-reviewed, commercially permissive open-access psycholinguistic datasets into a compact 41,346-lemma lookup table:

1. **Brysbaert Concreteness Norms (CC BY 4.0)**
   Brysbaert, M., Warriner, A. B., & Kuperman, V. (2014). *Concreteness ratings for 40 thousand generally known English word lemmas*. Behavior Research Methods, 46(3), 904–911.
   https://doi.org/10.3758/s13428-013-0403-5

2. **Warriner Valence, Arousal & Dominance Norms (CC BY 4.0)**
   Warriner, A. B., Kuperman, V., & Brysbaert, M. (2013). *Norms of valence, arousal, and dominance for 13,915 English lemmas*. Behavior Research Methods, 45(4), 1191–1207.
   https://doi.org/10.3758/s13428-012-0314-x

3. **The Glasgow Norms (CC BY 4.0)**
   Scott, G. G., Keitel, A., Becirspahic, M., Yao, B., & Sereno, S. C. (2019). *The Glasgow Norms: Ratings of 5,500 words on nine scales*. Behavior Research Methods, 51(3), 1258–1270.
   https://doi.org/10.3758/s13428-018-1099-3

4. **VADER Sentiment Lexicon (MIT License)**
   Hutto, C. J., & Gilbert, E. (2014). *VADER: A Parsimonious Rule-Based Model for Sentiment Analysis of Social Media Text*. ICWSM 2014.
   https://github.com/cjhutto/vaderSentiment

---

`data/semantic_registers.bin.gz` stores offline 4-bit quantized projections of the same 41,346 lemmas onto 16 bipolar semantic register & temporal axes, distilled once using:

5. **Model2Vec (`minishlab/potion-base-8M`, MIT License)**
   Tulkens, S., & van Dongen, T. (2024). *Model2Vec: Fast State-of-the-Art Static Embeddings*.
   https://huggingface.co/minishlab/potion-base-8M

6. **FrameAxis & Semantic Projection Geometry**
   - Kwak, H., An, J., & Ahn, Y.-Y. (2021). *FrameAxis: Characterizing Microframe Bias and Intensity with Word Embedding*. PeerJ Computer Science.
   - Grand, G., Blank, I. A., Pereira, F., & Fedorenko, E. (2022). *Semantic projection recovers rich human knowledge of multiple object features from word embeddings*. Nature Human Behaviour, 6, 975–987.
   - Mu, J., & Viswanath, P. (2018). *All-but-the-Top: Simple and Effective Postprocessing for Word Representations*. ICLR 2018.

7. **UDS-Time v1.0 Event Duration Corpus (CC BY-SA 4.0)** — used to fit the Ridge-projected `EventDuration` axis (axis 14) across 41,346 lemmas:
   Vashishtha, S., Van Durme, B., & White, A. S. (2019). *Fine-Grained Temporal Relation Extraction*. ACL 2019.
   https://decomp.io/data/

