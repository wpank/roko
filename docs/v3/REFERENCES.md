# REFERENCES -- Master Bibliography

> Canonical citation index for all Roko v3 documentation.
> 440+ unique entries across 31 topic sections (00--30).
>
> **Canonical source**: [gist.github.com/wpank/d60cde9d6f173384e6e8af1764f5452c](https://gist.github.com/wpank/d60cde9d6f173384e6e8af1764f5452c)
>
> **Format**: Each entry follows `**[Author(s), Year]** *Title*. Venue. arXiv:ID.` Entries for the checked
> works listed below keep a brief annotation; every other entry is a bare citation.
>
> **Last updated**: 2026-10-01

> **Only 72 works have been checked against the papers.** The 49 listed below were compared with each paper's full
> text (gap-785a4f, gap-0d996a, gap-11845c), and their entries keep their annotations. 23 more were checked where the
> docs cite them as evidence for a design decision (gap-1f72ac); their entries stay bare citations. Verdicts, evidence
> and section references for all 72 are in `tools/docs_integrity/content_audit.json` (`works`,
> `summary.earlier_full_reads` and `evidence_reads`). The audit found claims the papers do not support for 62% of the
> 45 most-described works, so the annotations of every other entry were removed: they had not been checked against
> the papers. Descriptions of the unchecked works elsewhere in the docs have not been checked against the papers
> either; read them as Roko's interpretation, not as what the paper reports.
>
> Checked (arXiv IDs): Meta-Harness (2603.28052); FrugalGPT (2305.05176); CoALA (2309.02427); GRASP (2605.29668); Darwin Gödel Machine (2505.22954); Let's Verify Step by Step (2305.20050); MemPro (2606.00619); Coordination as an Architectural Layer (2605.03310); Do Language Models Need Sleep? (2605.26099); LatentMAS (2511.20639); Truly Self-Improving Agents Require Intrinsic Metacognitive Learning (2506.05109); Agentic Context Engineering (ACE) (2510.04618); PEEK (2605.19932); AgentPRM (2511.08325); SkillZip (2608.11079); SiriuS (2502.04780); FederatedSkill (2606.03143); CLEAR (Beyond Accuracy) (2511.14136); Emergent Coordination in Multi-Agent Language Models (2510.05174); AgentsNet (2507.08616); Sleep-time Compute (2504.13171); IPFS (1407.3561); Recursive Self-Improvement in AI (survey) (2607.07663); TACO (2604.19572); Lost in the Middle (2307.03172); Memory Worth (When to Forget) (2604.12007); ActPlane (2606.25189); SkillReducer (2603.29919); Memory in the Age of AI Agents (2512.13564); Memory for Autonomous LLM Agents (2603.07670); Emotional RAG (2410.23041); LightMem (2510.18866); The Future of Continual Learning in the Era of Foundation Models (2506.03320); Agentic Artificial Intelligence: Architectures, Taxonomies, and Evaluation (2601.12560); Entropic Context Shaping (2601.11585); ReSkill (2606.01619); FadeMem (2601.18642); Tracking Capabilities for Safer Agents (2603.00991); Mesh Memory Protocol (2604.19540); AgentReputation (2605.00073); Cognitive Workspace (2508.13171); AI4AI-Bench (2608.20318); Reflexion (2303.11366); PASTE (Parallelizing Tool Execution and LLM Generation) (2603.18897); MAST (Why Do Multi-Agent LLM Systems Fail?) (2503.13657); HarnessX (2606.14249); Harness-Bench (2605.27922); Measuring Harness-Induced Belief Divergence (2607.04528); From Cognitive Architectures to Language Agents (mechanism-level review) (2607.23942).

---

## Table of Contents

- [00 -- Lifecycle and Finite Agency](#00----lifecycle-and-finite-agency)
- [01 -- Memory Consolidation](#01----memory-consolidation)
- [02 -- Affective Computing](#02----affective-computing)
- [03 -- Dreams and Offline Learning](#03----dreams-and-offline-learning)
- [04 -- Coordination and Multi-Agent](#04----coordination-and-multi-agent)
- [05 -- Biological Analogues](#05----biological-analogues)
- [06 -- Self-Learning Systems](#06----self-learning-systems)
- [07 -- Context Engineering](#07----context-engineering)
- [08 -- Security and Provenance](#08----security-and-provenance)
- [09 -- HDC and Vector Symbolic Architectures](#09----hdc-and-vector-symbolic-architectures)
- [10 -- Market Microstructure](#10----market-microstructure)
- [11 -- Streaming Algorithms](#11----streaming-algorithms)
- [12 -- Signal Processing](#12----signal-processing)
- [13 -- Philosophy](#13----philosophy)
- [14 -- Agent Harnesses and Tool Use](#14----agent-harnesses-and-tool-use)
- [15 -- Cybernetics and VSM](#15----cybernetics-and-vsm)
- [16 -- Active Inference](#16----active-inference)
- [17 -- Process Reward Models](#17----process-reward-models)
- [18 -- Collective Intelligence](#18----collective-intelligence)
- [19 -- Regulatory Compliance](#19----regulatory-compliance)
- [20 -- Cognitive Architectures](#20----cognitive-architectures)
- [21 -- Mechanism Design](#21----mechanism-design)
- [22 -- Protocol Standards](#22----protocol-standards)
- [23 -- Generational and Evolutionary](#23----generational-and-evolutionary)
- [24 -- 2025 Additions (Cross-Domain)](#24----2025-additions-cross-domain)
- [25 -- Research to Runtime](#25----research-to-runtime)
- [26 -- Harness Engineering (2026)](#26----harness-engineering-2026)
- [27 -- Agent Benchmarks and Evaluation (2025--2026)](#27----agent-benchmarks-and-evaluation-2025--2026)
- [28 -- Process Reward Models (2025--2026)](#28----process-reward-models-2025--2026)
- [29 -- Forgetting and Memory Governance (2025--2026)](#29----forgetting-and-memory-governance-2025--2026)
- [30 -- Agent Deployment and Production (2025--2026)](#30----agent-deployment-and-production-2025--2026)

---

## 00 -- Lifecycle and Finite Agency

**[Ray, 1991]** *An Approach to the Synthesis of Life.* Artificial Life II, Addison-Wesley, 1992.

**[Lenski et al., 2003]** *The Evolutionary Origin of Complex Features.* Nature, 423, 139--144.

**[Vostinar et al., 2019]** *Suicidal Selection: Programmed Cell Death Evolves as Adaptive Behavior under Spatial Structure.* Evolution, 73(5).

**[Werfel et al., 2017]** *How Short-Lived Agents Can Collectively Build Long-Lived Structures.* Artificial Life, 23(3).

**[Dohare et al., 2024]** *Loss of Plasticity in Deep Continual Learning.* Nature, 632.

**[Vela et al., 2022]** *Temporal Quality Degradation in AI Models.* Journal of Data and Information Quality, 14(1).

**[Sculley et al., 2015]** *Hidden Technical Debt in Machine Learning Systems.* NeurIPS.

**[Arbesman, 2012]** *The Half-Life of Facts: Why Everything We Know Has an Expiration Date.* Current/Penguin.

**[Ord, 2025]** *Is there a half-life for the success rates of AI agents?* Working paper.

**[Sims, 2003]** *Implications of Rational Inattention.* Journal of Monetary Economics, 50(3), 665--690.

**[Orseau & Ring, 2011]** *Self-Modification and Mortality in Artificial Agents.* AGI 2011.

**[Orseau & Armstrong, 2016]** *Safely Interruptible Agents.* UAI 2016.

**[Kreps et al., 1982]** *Rational Cooperation in the Finitely Repeated Prisoners' Dilemma.* Journal of Economic Theory, 27(2), 245--252.

**[Ohtsuki et al., 2006]** *A Simple Rule for the Evolution of Cooperation on Graphs and Social Networks.* Nature, 441, 502--505.

**[Nakamaru et al., 1997]** *The Evolution of Cooperation in a Lattice-Structured Population.* Journal of Theoretical Biology.

**[Smith, 1992]** *Byte-sized Evolution.* Nature, 355, 772--773.

**[Shuvaev et al., 2024]** *Encoding Innate Ability Through a Genomic Bottleneck.* PNAS, 121(39).

**[Hinton, 2022]** *The Forward-Forward Algorithm: Some Preliminary Investigations.* Working paper.

**[Ororbia & Friston, 2023]** *Mortal Computation.* Working paper.

**[Baldwin, 1896]** *A New Factor in Evolution.* American Naturalist, 30, 441--451.

**[Heard & Martienssen, 2014]** *Transgenerational Epigenetic Inheritance: Myths and Mechanisms.* Cell, 157(1), 95--109.

**[Bhoopchand et al., 2023]** *Learning few-shot imitation as cultural transmission.* Working paper.

**[Martin et al., 2016]** *Death and Suicide in Universal Artificial Intelligence.* AGI 2016.

**[Gerstgrasser et al., 2023]** *Selectively Sharing Experiences Improves Multi-Agent Reinforcement Learning.* Working paper.

**[Hayflick, 1961]** *The Serial Cultivation of Human Diploid Cell Strains.* Experimental Cell Research, 25(3), 585--621.

**[Kirkwood, 1977]** *Evolution of Ageing.* Nature, 270, 301--304.

**[Hanahan & Weinberg, 2000, 2011]** *The Hallmarks of Cancer.* Cell, 100(1) & 144(5).

**[Skulachev, 1999]** *Phenoptosis: Programmed Death of an Organism.* Biochemistry (Moscow), 64(12).

**[Ramsdell & Fowlkes, 1990]** *Clonal Deletion versus Clonal Anergy.* Science, 248(4961).

**[Simard, 2018]** *Mycorrhizal Networks Facilitate Tree Communication, Learning, and Memory.* In Memory and Learning in Plants, Springer.

---

## 01 -- Memory Consolidation

**[McClelland, McNaughton & O'Reilly, 1995]** *Why There Are Complementary Learning Systems in the Hippocampus and Neocortex.* Psychological Review, 102(3), 419--457.

**[Kumaran, Hassabis & McClelland, 2016]** *What Learning Systems do Intelligent Agents Need? Complementary Learning Systems Theory Updated.* Trends in Cognitive Sciences, 20(7), 512--534.

**[O'Reilly et al., 2014]** *Complementary Learning Systems.* Cognitive Science, 38(Suppl 1).

**[McCloskey & Cohen, 1989]** *Catastrophic Interference in Connectionist Networks.* Psychology of Learning and Motivation, 24, 109--165.

**[Richards & Frankland, 2017]** *The Persistence and Transience of Memory.* Neuron, 94(6), 1071--1084.

**[Ebbinghaus, 1885]** *Uber das Gedachtnis (Memory: A Contribution to Experimental Psychology).* Leipzig.

**[Davis & Zhong, 2017]** *The Biology of Forgetting -- A Perspective.* Neuron, 95(3), 490--503.

**[Hardt, Nader & Nadel, 2013]** *Decay Happens: The Role of Active Forgetting in Memory.* Trends in Cognitive Sciences, 17(3), 111--120.

**[Nader et al., 2000]** *Fear Memories Require Protein Synthesis in the Amygdala for Reconsolidation after Retrieval.* Nature, 406, 722--726.

**[Roediger & Karpicke, 2006]** *Test-Enhanced Learning: Taking Memory Tests Improves Long-Term Retention.* Psychological Science, 17(3), 249--255.

**[Cepeda et al., 2006]** *Distributed Practice in Verbal Recall Tasks.* Psychological Bulletin, 132(3), 354--380.

**[Wilson & McNaughton, 1994]** *Reactivation of Hippocampal Ensemble Memories During Sleep.* Science, 265(5172), 676--679.

**[Mattar & Daw, 2018]** *Prioritized Memory Access Explains Planning and Hippocampal Replay.* Nature Neuroscience, 21(11), 1609--1617.

**[Schaul et al., 2016]** *Prioritized Experience Replay.* ICLR 2016. arXiv:1511.05952.

**[Stickgold, 2005]** *Sleep-Dependent Memory Consolidation.* Nature, 437, 1272--1278.

**[Born & Wilhelm, 2012]** *System Consolidation of Memory During Sleep.* Psychological Research, 76, 192--203.

**[Tononi & Cirelli, 2014]** *Sleep and the Price of Plasticity.* Neuron, 81(1), 12--34.

**[Park et al., 2023]** *Generative Agents: Interactive Simulacra of Human Behavior.* UIST 2023. arXiv:2304.03442.

**[Chhikara et al., 2025]** *Mem0: Building Production-Ready AI Agents with Scalable Long-Term Memory.* arXiv:2504.19413.

**[Xu et al., 2025]** *A-MEM: Agentic Memory for LLM Agents.* arXiv:2502.12110.

**[Anokhin et al., 2024]** *AriGraph: Learning Knowledge Graph World Models with Episodic Memory for LLM Agents.* arXiv:2407.04363.

**[Packer et al., 2023]** *MemGPT: Towards LLMs as Operating Systems.* arXiv:2310.08560.

**[Zhong et al., 2024]** *MemoryBank: Enhancing Large Language Models with Long-Term Memory.* AAAI 2024.

**[Xiong et al., 2025]** *How Memory Management Impacts LLM Agents: An Empirical Study of Experience-Following Behavior.* arXiv:2505.16067.

**[Hu et al., 2025]** *Memory in the Age of AI Agents: A Survey.* arXiv:2512.13564.
Brief annotation: Taxonomy of factual, experiential, and working memory for agents. Validates NeuroStore knowledge types.

**[Du et al., 2025]** *Rethinking Memory in LLM-based Agents.* arXiv:2505.00675.

**[Du, 2026]** *Memory for Autonomous LLM Agents: Mechanisms, Evaluation, and Emerging Frontiers.* arXiv:2603.07670.
Brief annotation: Write-manage-read formalization with five mechanism families for agent memory.

**[Honda et al., 2025]** *Human-Like Remembering and Forgetting in LLM Agents: An ACT-R-Inspired Memory Architecture.* HAI 2025.

**[Bartlett, 1932]** *Remembering: A Study in Experimental and Social Psychology.* Cambridge University Press.

**[Pink et al., 2025]** *Position: Episodic Memory is the Missing Piece for Long-Term LLM Agents.* arXiv:2502.06975.

**[Logan, 2026]** *Continuum Memory Architectures for Long-Horizon Agents.* arXiv:2601.09913.

---

## 02 -- Affective Computing

**[Mehrabian, 1996]** *Pleasure-Arousal-Dominance: A General Framework for Describing and Measuring Individual Differences in Temperament.* Current Psychology, 14(4), 261--292.

**[Russell & Mehrabian, 1977]** *Evidence for a Three-Factor Theory of Emotions.* Journal of Research in Personality, 11(3), 273--294.

**[Damasio, 1994]** *Descartes' Error: Emotion, Reason, and the Human Brain.* Putnam.

**[Bechara, Damasio & Damasio, 2000]** *Emotion, Decision Making and the Orbitofrontal Cortex.* Cerebral Cortex, 10(3), 295--307.

**[Bechara & Damasio, 2005]** *The Somatic Marker Hypothesis: A Neural Theory of Economic Decision.* Games and Economic Behavior, 52, 336--372.

**[Bower, 1981]** *Mood and Memory.* American Psychologist, 36(2), 129--148.

**[Blaney, 1986]** *Affect and Memory: A Review.* Psychological Bulletin, 99(2), 229--246.

**[Phelps, 2004]** *Human Emotion and Memory: Interactions of the Amygdala and Hippocampal Complex.* Current Opinion in Neurobiology, 14(2), 198--202.

**[Cahill & McGaugh, 1998]** *Mechanisms of Emotional Arousal and Lasting Declarative Memory.* Trends in Neurosciences, 21(7), 294--299.

**[Plutchik, 1980]** *Emotion: A Psychoevolutionary Synthesis.* Harper & Row.

**[Scherer, 2001]** *Appraisal Considered as a Process of Multilevel Sequential Checking.* In Appraisal Processes in Emotion, Oxford University Press.

**[Ortony, Clore & Collins, 1988]** *The Cognitive Structure of Emotions.* Cambridge University Press.

**[Gebhard, 2005]** *ALMA -- A Layered Model of Affect.* AAMAS 2005.

**[Zhang et al., 2024]** *Self-Emotion Blended Dialogue Generation in Social Simulation Agents.* SIGDIAL 2024.

**[Gadanho, 2003]** *Learning Behavior-Selection by Emotions and Cognition in a Multi-Goal Robot Task.* JMLR, 4, 385--412.

**[Barthet et al., 2022]** *Play with Emotion: Affect-Driven Reinforcement Learning.* 2022 10th International Conference on Affective Computing and Intelligent Interaction (ACII).

**[Seligman, 1972]** *Learned Helplessness.* Annual Review of Medicine, 23, 407--412.

**[van Haeringen et al., 2023]** *Emotion contagion in agent-based simulations of crowds: a systematic review.* Autonomous Agents and Multi-Agent Systems.

**[Walker & van der Helm, 2009]** *Overnight Therapy? The Role of Sleep in Emotional Brain Processing.* Psychological Bulletin, 135(5), 731--748.

**[Huang et al., 2024b]** *Emotional RAG.* arXiv:2410.23041.
Brief annotation: Emotion-aware retrieval-augmented generation. Informs affect-modulated context retrieval.

**[Zall et al., 2025]** *Intelligent Agents with Emotional Intelligence: Current Trends, Challenges, and Future Prospects.* arXiv:2511.20657.

**[Hegde & Jayalath, 2025]** *Emotions in the Loop: A Survey of Affective Computing for Emotional Support.* arXiv:2505.01542.

**[Fabiano, 2025]** *Affective Computing and Emotional Data: Challenges in Privacy Regulations.* arXiv:2509.20153.

---

## 03 -- Dreams and Offline Learning

**[Lacaux et al., 2021]** *Sleep onset is a creative sweet spot.* Science Advances, 7(50), eabj5866.

**[Lacaux et al., 2024]** *Embracing sleep-onset complexity.* Trends in Neurosciences, 47(4), 273--288.

**[Haar Horowitz et al., 2020]** *Dormio: A Targeted Dream Incubation Device.* Consciousness and Cognition, 83, 102938.

**[Horowitz et al., 2023]** *Targeted Dream Incubation at Sleep Onset Increases Post-Sleep Creativity.* Scientific Reports, 13, 7319.

**[Hafner et al., 2025]** *DreamerV3: Mastering Diverse Domains through World Models.* Working paper.

**[Ha & Schmidhuber, 2018]** *World Models.* arXiv:1803.10122.

**[Lin et al., 2025]** *Sleep-time Compute: Beyond Inference Scaling at Test-Time.* arXiv:2504.13171.
Brief annotation: Offline compute during idle periods improves test-time performance. Direct validation of the Dreams subsystem.

**[Sorrenti et al., 2024]** *Wake-Sleep Consolidated Learning.* arXiv:2401.08623.

**[Wagner et al., 2004]** *Sleep Inspires Insight.* Nature, 427, 352--355.

**[Chen et al., 2024]** *Enhancing LLM Agents for Code Generation with Possibility and Pass-rate Prioritized Experience Replay.* arXiv:2410.12236.

**[Wang et al., 2024]** *Prioritized Generative Replay.* arXiv:2410.18082.

**[Van de Ven et al., 2020]** *Brain-Inspired Replay for Continual Learning with Artificial Neural Networks.* Nature Communications, 11, 4069.

**[Boden, 2004]** *The Creative Mind: Myths and Mechanisms.* 2nd ed. Routledge.

**[Pearl, 2009]** *Causality: Models, Reasoning, and Inference.* 2nd ed. Cambridge University Press.

**[Derrida, 1993]** *Specters of Marx.* Routledge (English translation 1994).

**[Behrouz et al., 2025]** *Language Models Need Sleep: Learning to Self-Modify and Consolidate Memories.* OpenReview. arXiv:2606.03979.

**[Tutuncuoglu, 2025]** *NeuroDream: A Sleep-Inspired Memory Consolidation Framework for Artificial Neural Networks.* SSRN:5377250.

**[Fang et al., 2025]** *LightMem: Lightweight and Efficient Memory-Augmented Generation.* arXiv:2510.18866.
Brief annotation: Up to 10.9% accuracy gain and up to 117x fewer tokens in its v1 abstract (later versions report up to 7.7%/29.3% and 106x/117x online), with consolidation moved offline into a sleep-time update (§3.3).

**[Xie, 2025]** *Learning to Forget: Sleep-Inspired Memory Consolidation for Resolving Proactive Interference in Large Language Models.* arXiv:2603.14517.

**[Ravindran, 2025]** *CosmoCore: Affective Dream-Replay Reinforcement Learning for Code Generation.* arXiv:2510.18895.

**[Ye et al., 2026]** *Auto-Dreamer.* arXiv:2605.20616.

**[Behrouz et al., 2026]** *Language Models Need Sleep: Learning to Self-Modify and Consolidate Memories.* arXiv:2606.03979.

**[Lee et al., 2026]** *Do Language Models Need Sleep? Offline Recurrence for Improved Online Inference.* arXiv:2605.26099.
Brief annotation: Offline recurrent passes consolidate context into fast weights; longer sleep improves accuracy (§5, §6). Further validates the dream approach.

**[Li et al., 2026]** *TiMem: Temporal-Hierarchical Memory Consolidation for Long-Horizon Conversational Agents.* arXiv:2601.02845.

**[Phasor Agents, 2026]** *Phasor Agents: Oscillatory Graphs with Three-Factor Plasticity and Sleep-Staged Learning.* arXiv:2601.04362.

---

## 04 -- Coordination and Multi-Agent

**[Grasse, 1959]** *La reconstruction du nid et les coordinations interindividuelles.* Insectes Sociaux, 6(1), 41--80.

**[Theraulaz & Bonabeau, 1999]** *A Brief History of Stigmergy.* Artificial Life, 5(2), 97--116.

**[Parunak et al., 2002]** *Digital Pheromone Mechanisms for Coordination of Unmanned Vehicles.* AAMAS 2002.

**[Dorigo & Gambardella, 1997]** *Ant Colony System: A Cooperative Learning Approach to the Traveling Salesman Problem.* IEEE Transactions on Evolutionary Computation, 1(1), 53--66.

**[Xuan et al., 2026]** *Dual-Trail Stigmergic Coordination Enables Robust Three-Dimensional Underwater Swarm Coverage.* Journal of Marine Science and Engineering, 14(2).

**[Grossman & Stiglitz, 1980]** *On the Impossibility of Informationally Efficient Markets.* American Economic Review, 70(3), 393--408.

**[Fontana et al., 2024]** *Nicer Than Humans: How Do LLMs Behave in the Prisoner's Dilemma?* arXiv:2406.13605v2.

**[Rossetti et al., 2025]** *Dynamics of Cooperation in Concurrent Games.* Nature Communications, 16.

**[Google, 2025]** *Agent-to-Agent (A2A) Protocol Specification.* google.github.io.

**[Anthropic, 2024]** *Model Context Protocol (MCP) Specification.* modelcontextprotocol.io.

**[Esposito, 2010]** *Communitas: The Origin and Destiny of Community.* Stanford University Press.

**[Esposito, 2011]** *Immunitas: The Protection and Negation of Life.* Polity.

**[Riedl, 2025]** *Emergent Coordination in Multi-Agent Language Models.* arXiv:2510.05174.
Brief annotation: Information-theoretic framework measuring dynamical emergence in multi-agent LLM systems. Validates Collective architecture.

**[Tran et al., 2025]** *Multi-Agent Collaboration Mechanisms: A Survey of LLMs.* arXiv:2501.06322.

**[Boldini et al., 2024]** *Stigmergy: From Mathematical Modelling to Control.* Proceedings of the Royal Society A.

**[Salman et al., 2024]** *Automatic Design of Stigmergy-Based Behaviours for Robot Swarms.* Communications Engineering, Nature.

**[Starominski-Uehara, 2025]** *Stigmergy Facilitates Emergent Patterns in Academic Communication.* Research Square.

**[Parfenova et al., 2025]** *Emergent Convergence in Multi-Agent LLM Annotation.* arXiv:2512.00047.

**[Sudhakar, 2025]** *Multi-Agent Language Models: Advancing Cooperation, Coordination, and Adaptation.* arXiv:2506.09331.

**[La Malfa et al., 2025]** *Large Language Models Miss the Multi-Agent Mark.* arXiv:2505.21298.

**[Groetschla et al., 2025]** *AgentsNet: Coordination and Collaborative Reasoning in Multi-Agent LLMs.* arXiv:2507.08616.
Brief annotation: Distributed coordination benchmark probing up to 100 agents. Evaluation methodology for Collectives.

**[Agashe et al., 2025]** *LLM-Coordination: Evaluating Multi-agent Coordination Abilities.* NAACL 2025.

**[Jannelli et al., 2025]** *Agentic LLMs in the supply chain: towards autonomous multi-agent consensus-seeking.* International Journal of Production Research.

**[Zou et al., 2025]** *Latent Collaboration in Multi-Agent Systems.* arXiv:2511.20639. ICML 2026 Spotlight.
Brief annotation: Latent-space communication achieves up to 14.6% higher accuracy, 4-4.3x faster inference. Frontier for pheromone communication.

**[Yang et al., 2026]** *FederatedSkill: Federated Learning for Agentic Skill Evolution.* arXiv:2606.03143.
Brief annotation: Up to 44.4% higher success than self-evolving baselines via semantic skill diffs. Informs cross-workspace knowledge transfer.

**[Nechepurenko & Shuvalov, 2026]** *Coordination as Architectural Layer.* arXiv:2605.03310.
Brief annotation: Multi-agent systems fail in production at 41--87%, mostly from coordination defects (§1, citing Cemri et al. 2025). Validates explicit coordination architecture.

---

## 05 -- Biological Analogues

**[Charnov, 1976]** *Optimal Foraging, the Marginal Value Theorem.* Theoretical Population Biology, 9(2), 129--136.

**[Stephens & Krebs, 1986]** *Foraging Theory.* Princeton University Press.

**[Pirolli & Card, 1999]** *Information Foraging.* Psychological Review, 106(4), 643--675.

**[de Castro & Timmis, 2002]** *Artificial Immune Systems: A New Computational Intelligence Approach.* Springer.

**[Odling-Smee, Laland & Feldman, 2003]** *Niche Construction: The Neglected Process in Evolution.* Princeton University Press.

**[Kauffman, 1993]** *The Origins of Order: Self-Organization and Selection in Evolution.* Oxford University Press.

**[Turing, 1952]** *The Chemical Basis of Morphogenesis.* Philosophical Transactions of the Royal Society B, 237(641), 37--72.

**[Gierer & Meinhardt, 1972]** *A Theory of Biological Pattern Formation.* Kybernetik, 12(1), 30--39.

**[Kondo & Miura, 2010]** *Reaction-Diffusion Model as a Framework for Understanding Biological Pattern Formation.* Science, 329(5999), 1616--1620.

**[Yerkes & Dodson, 1908]** *The Relation of Strength of Stimulus to Rapidity of Habit-Formation.* Journal of Comparative Neurology and Psychology, 18(5), 459--482.

**[Holldobler & Wilson, 2008]** *The Superorganism.* W.W. Norton.

**[Camazine et al., 2001]** *Self-Organization in Biological Systems.* Princeton University Press.

**[Murray, 2003]** *Mathematical Biology II: Spatial Models and Biomedical Applications.* Springer.

**[Lotka, 1925]** *Elements of Physical Biology.* Williams & Wilkins.

**[Volterra, 1926]** *Fluctuations in the Abundance of a Species Considered Mathematically.* Nature, 118, 558--560.

**[Nealson, Platt & Hastings, 1970]** *Cellular Control of the Synthesis and Activity of the Bacterial Luminescent System.* Journal of Bacteriology, 104(1), 313--322.

**[Miller & Bassler, 2001]** *Quorum Sensing in Bacteria.* Annual Review of Microbiology, 55, 165--199.

**[Ardiny & Beigzadeh, 2024]** *Enhancing Radioactive Environment Exploration with Bio-Inspired Swarm Robotics.* Robotics and Autonomous Systems.

**[Lacosse et al., 2026]** *Emerging Human-like Strategies for Semantic Memory Foraging in Large Language Models.* arXiv:2603.01822.

**[Moore, 2025]** *Optimal Foraging in Memory Retrieval: Evaluating Random Walks and Metropolis-Hastings Sampling in Modern Semantic Spaces.* arXiv:2511.12759.

---

## 06 -- Self-Learning Systems

**[Shinn et al., 2023]** *Reflexion: Language Agents with Verbal Reinforcement Learning.* NeurIPS 2023. arXiv:2303.11366.
Brief annotation: Verbal self-reflection as reinforcement signal. 91% HumanEval. Foundational for the playbook enrichment system.

**[Zhao et al., 2024]** *ExpeL: LLM Agents Are Experiential Learners.* arXiv:2308.10144.

**[Wang et al., 2023]** *Voyager: An Open-Ended Embodied Agent with Large Language Models.* arXiv:2305.16291.

**[Lee et al., 2026]** *Meta-Harness: End-to-End Optimization of Model Harnesses.* arXiv:2603.28052.
Brief annotation: The 6x harness gap its §1 quotes is SWE-bench Mobile's result (Tian et al. 2026), not its own. Core thesis for Roko's approach.

**[Pan et al., 2026]** *Natural-Language Agent Harnesses.* arXiv:2603.25723.

**[Kapoor et al., 2026]** *HAL: A Holistic Agent Leaderboard.* ICLR 2026.

**[Guo et al., 2024]** *EvoPrompt: Connecting LLMs with Evolutionary Algorithms.* arXiv:2309.08532.

**[Fernando et al., 2024]** *Promptbreeder: Self-Referential Self-Improvement via Prompt Evolution.* arXiv:2309.16797.

**[Khattab et al., 2024]** *DSPy: Compiling Declarative Language Model Calls into Self-Improving Pipelines.* ICLR 2024. arXiv:2310.03714.

**[Opsahl-Ong et al., 2024]** *MIPROv2: Optimizing Instructions and Demonstrations for Multi-Stage Language Model Programs.* EMNLP 2024. arXiv:2406.11695.

**[Hu et al., 2025]** *Automated Design of Agentic Systems (ADAS).* ICLR 2025.

**[Lightman et al., 2024]** *Let's Verify Step by Step.* arXiv:2305.20050.
Brief annotation: Process reward models for step-level verification. Foundational for the Gate pipeline.

**[Song et al., 2025]** *Mind the Gap: Examining the Self-Improvement Capabilities of Large Language Models.* ICLR 2025.

**[Huang et al., 2024]** *Large Language Models Cannot Self-Correct Reasoning Yet.* ICLR 2024.

**[Pan et al., 2024]** *Spontaneous Reward Hacking in Iterative Self-Refinement.* arXiv:2407.04549.

**[Argyris & Schon, 1978]** *Organizational Learning.* Addison-Wesley.

**[Mishler, 2025]** *Bandits in your LLM Gateway: Improve LLM Applications Faster with Adaptive Experimentation (A/B Testing).* Working paper.

**[Hong et al., 2026]** *MASPOB: Bandit-Based Prompt Optimization for Multi-Agent Systems with Graph Neural Networks.* Working paper. arXiv:2603.02630.

**[Ge et al., 2025]** *SAMULE: Self-Learning Agents Enhanced by Multi-level Reflection.* EMNLP 2025. arXiv:2509.20562.

**[Ozer et al., 2025]** *MAR: Multi-Agent Reflexion Improves Reasoning Abilities in LLMs.* arXiv:2512.20845.

**[Kang et al., 2025]** *Self-Evolving LLMs via Continual Instruction Tuning.* arXiv:2509.18133.

**[Bell et al., 2025]** *The Future of Continual Learning in the Era of Foundation Models.* arXiv:2506.03320.
Brief annotation: Survey of continual learning for foundation models. Validates NeuroStore's non-parametric approach.

**[GRASP, 2026]** *GRASP: Gated Regression-Aware Skill Proposer for Self-Improving LLM Agents.* arXiv:2605.29668.
Brief annotation: Regression-gated admission for new strategies. 40.6% to 88.8% on MedAgentBench. Target for playbook admission.

**[Zhao et al., 2025]** *SiriuS: Self-improving Multi-agent Systems via Bootstrapped Reasoning.* arXiv:2502.04780.
Brief annotation: Augment failed episodes rather than discarding them. Informs failure-based learning.

**[Bai et al., 2026]** *SkillZip: MDL Compression for Skill Libraries.* arXiv:2608.11079.
Brief annotation: MDL compression prevents unbounded skill library growth.

**[Zhang et al., 2025]** *Darwin Godel Machine: Open-Ended Evolution of Self-Improving Agents.* arXiv:2505.22954.
Brief annotation: Open-ended self-improvement through evolutionary architecture search.

**[Liu & van der Schaar, 2025]** *Truly Self-Improving Agents Require Intrinsic Metacognitive Learning.* ICML 2025. arXiv:2506.05109.
Brief annotation: Intrinsic metacognition required for genuine self-improvement. Validates the meta-cognition step.

---

## 07 -- Context Engineering

**[Zhang et al., 2026]** *ACE: Agentic Context Engineering.* ICLR 2026. arXiv:2510.04618.
Brief annotation: Generator-Reflector-Curator cycle with +10.6% improvement. Foundational for context assembly.

**[Vijayvargiya & Lokesh, 2025]** *Efficient On-Device Agents via Adaptive Context Management.* arXiv:2511.03728.

**[Kang et al., 2025]** *ACON: Optimizing Context Compression for Long-horizon LLM Agents.* arXiv:2510.00615.

**[Lindenbauer et al., 2025]** *The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management.* NeurIPS 2025.

**[Cohen-Wang et al., 2024]** *ContextCite: Attributing Model Generation to Context.* arXiv:2409.00729.

**[Lewis et al., 2020]** *Retrieval-Augmented Generation for Knowledge-Intensive NLP Tasks.* NeurIPS 2020. arXiv:2005.11401.

**[Sarthi et al., 2024]** *RAPTOR: Recursive Abstractive Processing for Tree-Organized Retrieval.* ICLR 2024.

**[Gutierrez et al., 2024]** *HippoRAG: Neurobiologically-Inspired Long-Term Memory for LLMs.* arXiv:2405.14831.

**[Liu et al., 2024]** *Lost in the Middle: How Language Models Use Long Contexts.* TACL 2024. arXiv:2307.03172.
Brief annotation: U-shaped attention in long contexts. Foundational for position-based prompt assembly.

**[Du et al., 2025]** *Context Length Alone Hurts LLM Performance Despite Perfect Retrieval.* EMNLP 2025.

**[Shi et al., 2023]** *Large Language Models Can Be Easily Distracted by Irrelevant Context.* ICML 2023.

**[Joren et al., 2025]** *Sufficient Context: A New Lens on Retrieval Augmented Generation Systems.* ICLR 2025.

**[Anthropic, 2025]** *Context Engineering for Agents.* anthropic.com.

**[Karpathy, 2026]** *autoresearch.* GitHub.

**[Wei et al., 2022]** *Chain-of-Thought Prompting Elicits Reasoning in Large Language Models.* NeurIPS 2022. arXiv:2201.11903.

**[Pan et al., 2024]** *LLMLingua-2: Data Distillation for Efficient and Faithful Task-Agnostic Prompt Compression.* ACL 2024.

**[Factory.ai, 2026]** *Evaluating Context Compression for Long-Context LLM Applications.* 2026.

**[Gu et al., 2026]** *PEEK: Context Map as an Orientation Cache for Long-Context LLM Agents.* arXiv:2605.19932.
Brief annotation: Constant-token orientation cache with Distiller/Cartographer/Evictor. 93--145 fewer iterations, 1.7--5.8x lower cost. Target for 10th SystemPromptBuilder layer.

**[VISTA, 2026]** *LLM Agents Are Latent Context Managers: Eliciting Self-Managed Context via State Proprioception.* arXiv:2606.30005.

**[Kim, 2026]** *ECS: Entropic Context Shaping.* arXiv:2601.11585.
Brief annotation: Entropy-based context shaping. Provides information-theoretic context management.

**[Lin et al., 2026]** *Scroll: Context as Executable Environment.* arXiv:2608.21690.

**[Ren et al., 2026]** *A Self-Evolving Framework for Efficient Terminal Agents via Observational Context Compression.* arXiv:2604.19572.
Brief annotation: Self-evolving compression for terminal output. Informs gate output compression.

**[Mason, 2026]** *Arbiter: Detecting Interference in LLM Agent System Prompts.* arXiv:2603.08993.

**[Li et al., 2025]** *Prompt Compression for Large Language Models: A Survey.* arXiv:2410.12388.

**[Xu et al., 2025]** *Chain of Draft.* arXiv:2502.18600.

**[LLMLingua-2, 2024]** *LLMLingua-2.* ACL Findings 2024. arXiv:2403.12968.

**[Xu et al., 2024]** *RECOMP.* ICLR 2024. arXiv:2310.04408.

**[Murthy et al., 2025]** *Promptomatix: An Automatic Prompt Optimization Framework for Large Language Models.* arXiv:2507.14241.

---

## 08 -- Security and Provenance

**[Debenedetti et al., 2025]** *Defeating Prompt Injections by Design.* arXiv.

**[OWASP, 2025]** *Top 10 for LLM Applications.* 2025.

**[OWASP, 2025b]** *Agentic Security Initiative Top 10.* 2025.

**[Bai et al., 2022]** *Constitutional AI: Harmlessness from AI Feedback.* arXiv:2212.08073.

**[Omohundro, 2008]** *The Basic AI Drives.* Proceedings of AGI 2008.

**[Cohen, 1987]** *Computer Viruses: Theory and Experiments.* Computers & Security, 6(1), 22--35.

**[Zhang et al., 2025]** *CVaR-Constrained Policy Optimization for Safe Reinforcement Learning.* 2025.

**[Chuang et al., 2024]** *TEE.Fail.* 2024.

**[C2PA]** *Coalition for Content Provenance and Authenticity Standard.* c2pa.org.

**[W3C, 2022]** *Decentralized Identifiers (DIDs) v1.0.* W3C Recommendation.

**[Dennis & Van Horn, 1966]** *Programming Semantics for Multiprogrammed Computations.* Communications of the ACM, 9(3), 143--155.

**[Koohestani, 2025]** *AgentGuard: Runtime Verification of AI Agents.* arXiv:2509.23864.

**[Bühler et al., 2025]** *AgentBound: Securing Execution Boundaries of AI Agents.* arXiv:2510.21236.

**[Xing et al., 2025]** *MCP-Guard: A Multi-Stage Defense-in-Depth Framework for Securing Model Context Protocol in Agentic AI.* arXiv preprint; Findings of ACL 2026.

**[Berkenkamp et al., 2017]** *Safe Model-based Reinforcement Learning with Stability Guarantees.* NeurIPS 2017. arXiv:1705.08551.

**[Schulman et al., 2015]** *Trust Region Policy Optimization.* ICML 2015. arXiv:1502.05477.

**[Alshiekh et al., 2018]** *Safe Reinforcement Learning via Shielding.* AAAI 2018. arXiv:1708.08611.

**[Dalrymple et al., 2024]** *Towards Guaranteed Safe AI.* arXiv:2405.06624.

**[Sbai, 2025]** *Model Checking Deep Neural Networks.* Frontiers in Computer Science.

**[Odersky et al., 2026]** *Tracking Capabilities for Safer Agents.* arXiv:2603.00991. Best Paper ACM CAIS 2026.
Brief annotation: Capture checking as complement to Roko's capability system.

**[Zheng et al., 2026]** *ActPlane: Programmable OS-Level Policy Enforcement for Agent Harnesses.* arXiv:2606.25189.
Brief annotation: eBPF kernel-level enforcement. Deployable substrate for tool cooldown/isolation.

**[Cai et al., 2026]** *Ghost in the Agent: Redefining Information Flow Tracking for LLM Agents.* arXiv:2604.23374.

**[Li et al., 2026]** *VIGIL: SMT Behavioral Specs.* arXiv:2606.26524.

---

## 09 -- HDC and Vector Symbolic Architectures

**[Kanerva, 1988]** *Sparse Distributed Memory.* MIT Press.

**[Kanerva, 2009]** *Hyperdimensional Computing: An Introduction to Computing in Distributed Representation with High-Dimensional Random Vectors.* Cognitive Computation, 1(2), 139--159.

**[Kleyko et al., 2022]** *A Survey on Hyperdimensional Computing aka Vector Symbolic Architectures.* ACM Computing Surveys, 55(6), Article 130.

**[Kleyko et al., 2022]** *Vector Symbolic Architectures as a Computing Framework for Emerging Hardware.* Proceedings of the IEEE. arXiv:2106.05268.

**[Frady, Kleyko & Sommer, 2021]** *Computing on Functions Using Randomized Vector Representations.* arXiv:2109.03429.

**[Johnson & Lindenstrauss, 1984]** *Extensions of Lipschitz Mappings into a Hilbert Space.* Contemporary Mathematics, 26, 189--206.

**[Charikar, 2002]** *Similarity Estimation Techniques from Rounding Algorithms.* STOC 2002.

**[Indyk & Motwani, 1998]** *Approximate Nearest Neighbors: Towards Removing the Curse of Dimensionality.* STOC 1998.

**[Kulis & Darrell, 2009]** *Learning to Hash with Binary Reconstructive Embeddings.* NeurIPS 2009.

**[Cao et al., 2017]** *HashNet: Deep Learning to Hash by Continuation.* ICCV 2017.

**[Yuan et al., 2020]** *Central Similarity Quantization for Efficient Image and Video Retrieval.* CVPR 2020.

**[Ganesan et al., 2021]** *Learning with Holographic Reduced Representations.* NeurIPS 2021 (Spotlight).

**[Alam et al., 2023]** *Recasting Self-Attention with Holographic Reduced Representations (HRRFormer).* ICML 2023. arXiv:2305.19534.

**[Cakir et al., 2017]** *MIHash: Online Hashing with Mutual Information.* NeurIPS 2017.

**[Malkov & Yashunin, 2020]** *Efficient and Robust Approximate Nearest Neighbor using Hierarchical Navigable Small World Graphs.* IEEE TPAMI 2020.

**[Xu et al., 2023]** *SPFresh: Incremental In-Place Update for Billion-Scale Vector Search.* SIGMOD 2023.

**[Plate, 1994]** *Distributed Representations and Nested Compositional Structure.* PhD Dissertation, University of Toronto.

**[Heddes et al., 2024]** *HDC: A Framework for Stochastic Computation and Symbolic AI.* Journal of Big Data.

**[Hernández-Cano et al., 2024]** *Hyperdimensional computing with holographic and adaptive encoder.* Frontiers in AI.

**[Arbore et al., 2024]** *HPVM-HDC: A Heterogeneous Programming System for Accelerating Hyperdimensional Computing.* arXiv:2410.15179.

**[Cumbo & Chicco, 2025]** *Hyperdimensional Computing in Biomedical Sciences.* PMC review.

**[Anonymous, 2025]** *Optimal Hyperdimensional Representation for Learning and Cognitive Computation.* OpenReview.

**[Dewulf et al., 2025]** *The Hyperdimensional Transform for Distributional Modeling.* Neural Computing and Applications.

---

## 10 -- Market Microstructure

**[Milionis et al., 2023]** *Automated Market Making and Loss-Versus-Rebalancing.* Journal of Financial Economics.

**[Adams et al., 2024]** *UniswapX: Aggregating Automated Market Makers.* Uniswap Labs.

**[Adams et al., 2025]** *am-AMM: Auction-Managed Automated Market Maker.* Uniswap Research.

**[Hasbrouck, Rivera & Saleh, 2025]** *An Economic Model of a Decentralized Exchange with Concentrated Liquidity.* Management Science.

**[ERC-4626, 2022]** *ERC-4626: Tokenized Vault Standard.* Ethereum EIPs.

**[ERC-7265, 2023]** *ERC-7265: Circuit Breaker Standard.* Ethereum EIPs.

**[ERC-7540, 2023]** *ERC-7540: Asynchronous Redemption Vaults.* Ethereum EIPs.

**[Kelly, 1956]** *A New Interpretation of Information Rate.* Bell System Technical Journal, 35(4), 917--926.

**[Roy, 1952]** *Safety First and the Holding of Assets.* Econometrica, 20(3), 431--449.

**[Peters, 2019]** *The Ergodicity Problem in Economics.* Nature Physics, 15(12), 1216--1221.

**[Taleb, 2012]** *Antifragile: Things That Gain from Disorder.* Random House.

**[Taleb & Douady, 2013]** *Mathematical Definition, Mapping, and Detection of (Anti)Fragility.* Quantitative Finance, 13(11), 1677--1689.

---

## 11 -- Streaming Algorithms

**[Bifet & Gavalda, 2007]** *Learning from Time-Changing Data with Adaptive Windowing.* SIAM 2007.

**[Guo et al., 2017]** *On Calibration of Modern Neural Networks.* ICML 2017. arXiv:1706.04599.

**[Lakshminarayanan, Pritzel & Blundell, 2017]** *Simple and Scalable Predictive Uncertainty Estimation using Deep Ensembles.* NeurIPS 2017. arXiv:1612.01474.

**[Vovk, Gammerman & Shafer, 2005]** *Algorithmic Learning in a Random World.* Springer.

**[Farquhar et al., 2024]** *Detecting Hallucinations in Large Language Models Using Semantic Entropy.* Nature, 630.

**[Xiong et al., 2023]** *Can LLMs Express Their Uncertainty?* arXiv:2306.13063.

**[Dabney et al., 2018]** *Distributional Reinforcement Learning with Quantile Regression.* AAAI 2018.

**[Dabney et al., 2020]** *A Distributional Code for Value in Dopamine-Based Reinforcement Learning.* Nature, 577.

**[Hansen & Zilberstein, 2001]** *Monitoring and Control of Anytime Algorithms.* Artificial Intelligence, 126(1--2).

---

## 12 -- Signal Processing

**[Clark, 2013]** *Whatever Next? Predictive Brains, Situated Agents, and the Future of Cognitive Science.* Behavioral and Brain Sciences, 36(3), 181--204.

**[Carlsson, 2009]** *Topology and Data.* Bulletin of the AMS, 46(2), 255--308.

**[Gidea & Katz, 2018]** *Topological Data Analysis of Financial Time Series.* Physica A, 491, 820--834.

**[Bauer, 2021]** *Ripser: Efficient Computation of Vietoris-Rips Persistence Barcodes.* J. Applied and Computational Topology, 5, 391--423.

**[Perea & Harer, 2015]** *Sliding Windows and Persistence.* Foundations of Computational Mathematics, 15(3), 799--838.

**[Shannon, 1948]** *A Mathematical Theory of Communication.* Bell System Technical Journal, 27, 379--423 & 623--656.

**[Cover & Thomas, 2006]** *Elements of Information Theory.* 2nd ed. Wiley.

**[Simon, 1971]** *Designing Organizations for an Information-Rich World.* In Computers, Communications, and the Public Interest, Johns Hopkins Press.

**[Still et al., 2012]** *Thermodynamics of Prediction.* Physical Review Letters, 109(12), 120604.

**[Landauer, 1961]** *Irreversibility and Heat Generation in the Computing Process.* IBM Journal R&D, 5(3), 183--191.

**[Bennett, 1982]** *The Thermodynamics of Computation -- A Review.* International Journal of Theoretical Physics, 21(12), 905--940.

**[Su et al., 2025]** *Topological data analysis and topological deep learning beyond persistent homology: a review.* Artificial Intelligence Review, Springer. doi:10.1007/s10462-025-11462-w.

**[Anonymous, 2025]** *Persistent Homology-Based Unsupervised Anomaly Detection in Time Series.* OpenReview.

**[Liu et al., 2024]** *Multivariate Time-Series Anomaly Detection based on Enhancing Graph Attention Networks with Topological Analysis.* arXiv:2408.13082.

**[Yao et al., 2025]** *Change Point Detection in Financial Market Using Topological Data Analysis.* Systems, 13(10), 875.

**[Ichinomiya, 2025]** *Machine Learning of Time Series Using Persistent Homology.* Scientific Reports, Nature.

---

## 13 -- Philosophy

**[Heidegger, 1927]** *Being and Time (Sein und Zeit).* Max Niemeyer Verlag.

**[Jonas, 1966]** *The Phenomenon of Life: Toward a Philosophical Biology.* Northwestern University Press.

**[Camus, 1942]** *The Myth of Sisyphus.* Gallimard.

**[Camus, 1951]** *The Rebel.* Gallimard.

**[Derrida, 1993]** *Specters of Marx.* Routledge.

**[Fisher, 2009]** *Capitalist Realism: Is There No Alternative?* Zero Books.

**[Fisher, 2014]** *Ghosts of My Life.* Zero Books.

**[Whitehead, 1929]** *Process and Reality.* Macmillan.

**[Simondon, 1958]** *L'individuation a la lumiere des notions de forme et d'information.* Millon, 2005.

**[Merleau-Ponty, 1945]** *Phenomenology of Perception.* Gallimard.

**[Varela, Thompson & Rosch, 1991]** *The Embodied Mind: Cognitive Science and Human Experience.* MIT Press.

**[de Beauvoir, 1947]** *The Ethics of Ambiguity.* Citadel Press.

**[Sartre, 1943]** *Being and Nothingness.* Gallimard.

**[Parfit, 1984]** *Reasons and Persons.* Clarendon Press.

**[Benjamin, 1936]** *The Storyteller.* In Illuminations, Schocken Books.

**[Arendt, 1958]** *The Human Condition.* University of Chicago Press.

**[Popper, 1972]** *Objective Knowledge: An Evolutionary Approach.* Oxford University Press.

**[Bataille, 1949]** *The Accursed Share, Volume I.* Zone Books, 1991.

**[Han, 2015]** *The Burnout Society.* Stanford University Press.

**[Maturana & Varela, 1980]** *Autopoiesis and Cognition.* D. Reidel.

---

## 14 -- Agent Harnesses and Tool Use

**[Lee et al., 2026]** *Meta-Harness: End-to-End Optimization of Model Harnesses.* arXiv:2603.28052.
Brief annotation: The 6x harness gap its §1 quotes is SWE-bench Mobile's result (Tian et al. 2026), not its own. +7.7 points text classification, +4.7 points IMO math, 4x fewer tokens.

**[Pan et al., 2026]** *Natural-Language Agent Harnesses.* arXiv:2603.25723.

**[Kapoor et al., 2026]** *HAL: A Holistic Agent Leaderboard.* ICLR 2026.

**[Yang et al., 2024]** *SWE-agent: Agent-Computer Interfaces Enable Automated Software Engineering.* NeurIPS 2024.

**[Gauthier, 2024]** *Aider: AI Pair Programming in Your Terminal.* aider.chat.

**[Schluntz & Zhang, 2024]** *Building Effective Agents.* anthropic.com.

**[Chen, Zaharia & Zou, 2023]** *FrugalGPT: How to Use LLMs While Reducing Cost and Improving Performance.* arXiv:2305.05176.
Brief annotation: Cascade architectures achieve up to 98% cost reduction. Grounds the T0/T1/T2 cascade.

**[Ong et al., 2024]** *RouteLLM: Learning to Route LLMs with Preference Data.* arXiv:2406.18665.

**[Sumers et al., 2023]** *Cognitive Architectures for Language Agents (CoALA).* arXiv:2309.02427.
Brief annotation: Modular memory, structured action spaces and a decision cycle of planning (proposal, evaluation, selection) then execution (§4). It defines no 9-step pipeline; that list is Roko's.

**[Jimenez et al., 2024]** *SWE-bench: Can Language Models Resolve Real-World GitHub Issues?* ICLR 2024.

**[Shahul Es et al., 2024]** *RAGAS: Automated Evaluation of Retrieval Augmented Generation.* EACL 2024.

**[Saad-Falcon et al., 2024]** *ARES: An Automated Evaluation Framework for Retrieval-Augmented Generation Systems.* NAACL 2024.

**[Liu et al., 2024]** *AgentBench: Evaluating LLMs as Agents.* ICLR 2024.

**[Yao et al., 2023]** *ReAct: Synergizing Reasoning and Acting in Language Models.* ICLR 2023. arXiv:2210.03629.

**[Zhou et al., 2024]** *Language Agent Tree Search Unifies Reasoning, Acting, and Planning.* ICML 2024. arXiv:2310.04406.

**[Yao et al., 2023b]** *Tree of Thoughts: Deliberate Problem Solving with Large Language Models.* NeurIPS 2023. arXiv:2305.10601.

**[Jia & Li, 2025]** *AutoTool: Efficient Tool Selection for Large Language Model Agents.* AAAI 2026. arXiv:2511.14650.

**[Anonymous, 2025]** *Parallelizing Tool Execution and LLM Generation for Low-Latency Agent Serving.* Microsoft Research. arXiv:2603.18897.
Brief annotation: 48.5% shorter average task completion time via speculative tool execution (v1 abstract; 43.5% in the current version).

**[Zhai et al., 2026]** *ToolCaching: Towards Efficient Caching for LLM Tool-calling.* arXiv:2601.15335.

**[Zhang et al., 2025]** *Agentic Plan Caching.* arXiv:2506.14852.

**[Red Hat, 2025]** *Tool RAG: Next Breakthrough in Scalable AI Agents.* 2025.

---

## 15 -- Cybernetics and VSM

**[Wiener, 1948]** *Cybernetics: Or Control and Communication in the Animal and the Machine.* MIT Press.

**[Ashby, 1956]** *An Introduction to Cybernetics.* Chapman & Hall.

**[Conant & Ashby, 1970]** *Every Good Regulator of a System Must Be a Model of That System.* International Journal of Systems Science, 1(2), 89--97.

**[Beer, 1972]** *The Brain of the Firm.* Allen Lane.

**[Beer, 1984]** *The Viable System Model: Its Provenance, Development, Methodology and Pathology.* J. Operational Research Society, 35(1), 7--25.

**[Maturana & Varela, 1980]** *Autopoiesis and Cognition.* D. Reidel.

**[Varela, 1991]** *Organism: A Meshwork of Selfless Selves.* In Organism and the Origins of Self, Springer.

**[Boyd, 1987]** *Patterns of Conflict.* Unpublished.

**[Maxwell, 1868]** *On Governors.* Proceedings of the Royal Society.

**[Powers, 1973]** *Behavior: The Control of Perception.* Aldine.

**[Sterling, 2012]** *Allostasis: A Model of Predictive Regulation.* Physiology & Behavior.

**[Cannon, 1932]** *The Wisdom of the Body.* W.W. Norton.

**[Tosey, Visser & Saunders, 2012]** *The Origins and Conceptualizations of Triple-Loop Learning.* Management Learning, 43(3), 291--307.

**[Von Foerster, 1979]** *Cybernetics of Cybernetics.* In Communication and Control in Society, Gordon and Breach.

**[Bateson, 1972]** *Steps to an Ecology of Mind.* Ballantine.

**[Lo, 2004]** *The Adaptive Markets Hypothesis.* Journal of Portfolio Management, 30(5), 15--29.

**[Soros, 1987]** *The Alchemy of Finance.* Simon & Schuster.

---

## 16 -- Active Inference

**[Friston, 2006]** *A Free Energy Principle for the Brain.* Journal of Physiology--Paris, 100(1--3), 70--87.

**[Friston, 2010]** *The Free-Energy Principle: A Unified Brain Theory?* Nature Reviews Neuroscience, 11(2), 127--138.

**[Friston et al., 2015]** *Active Inference and Epistemic Value.* Cognitive Neuroscience, 6(4), 187--214.

**[Millidge, Tschantz & Buckley, 2021]** *Whence the Expected Free Energy?* Neural Computation, 33(2), 447--482.

**[Parr, Pezzulo & Friston, 2022]** *Active Inference: The Free Energy Principle in Mind, Brain, and Behavior.* MIT Press.

**[Itti & Baldi, 2005]** *Bayesian Surprise Attracts Human Attention.* NeurIPS 2005.

**[Prakki, 2024]** *Active Inference for Self-Organizing Multi-LLM Systems: A Bayesian Thermodynamic Approach to Adaptation.* arXiv:2412.10425.

**[Choudhury et al., 2025]** *BED-LLM: Intelligent Information Gathering with LLMs and Bayesian Experimental Design.* Oxford. arXiv.

**[Heins et al., 2022]** *pymdp: A Python Library for Active Inference on Discrete State Spaces.* JOSS.

**[Rao & Ballard, 1999]** *Predictive Coding in the Visual Cortex.* Nature Neuroscience, 2(1), 79--87.

**[Doya, 2002]** *Metalearning and Neuromodulation.* Neural Networks, 15(4--6), 495--506.

**[Rescorla & Wagner, 1972]** *A Theory of Pavlovian Conditioning.* In Classical Conditioning II, Appleton-Century-Crofts.

**[Shafiei et al., 2025]** *Distributionally Robust Free Energy Principle for Decision-Making.* Nature Communications, 17, 707.

**[van de Laar et al., 2024]** *Synthetic Active Inference Agents, Part II: Variational Message Updates.* arXiv:2306.02733.

**[Raffa & Acciai, 2024]** *Free Energy Principle and Active Inference in Neural Language Models.* CEUR-WS Vol-3923.

---

## 17 -- Process Reward Models

**[Lightman et al., 2024]** *Let's Verify Step by Step.* arXiv:2305.20050.
Brief annotation: Step-level verification outperforms outcome-only. Grounds per-gate verification in the pipeline.

**[Song et al., 2025]** *Mind the Gap: Examining the Self-Improvement Capabilities of Large Language Models.* ICLR 2025.

**[Huang et al., 2024]** *Large Language Models Cannot Self-Correct Reasoning Yet.* ICLR 2024.

**[Pan et al., 2024]** *Spontaneous Reward Hacking in Iterative Self-Refinement.* arXiv:2407.04549.

**[Agrawal et al., 2026]** *GEPA: Reflective Prompt Evolution.* ICLR (Oral) 2026. arXiv:2507.19457.

**[Jin et al., 2025]** *Search-R1: Training LLMs to Reason and Leverage Search Engines with Reinforcement Learning.* 2025. arXiv:2503.09516.

**[Xiong et al., 2025]** *Supervising the search process produces reliable and generalizable information-seeking agents.* 2025.

**[Wei et al., 2022]** *Chain-of-Thought Prompting.* NeurIPS 2022. arXiv:2201.11903.

**[Wang et al., 2023]** *Self-Consistency Improves Chain of Thought Reasoning.* ICLR 2023.

**[Xi et al., 2025]** *AgentPRM: Agent Process Reward Model.* arXiv:2511.08325. WWW 2026.
Brief annotation: Continuous progress signals via TD + GAE. 8x compute efficiency. Target for gate continuous signals.

**[Krsteski et al., 2026]** *Messier: A High-Resolution Corpus for Cross-Benchmark Agent Evaluation.* arXiv:2607.25891.

**[Song et al., 2026]** *PACE: A Proxy for Agentic Capability Evaluation.* arXiv:2607.02032.

**[Mukhal et al., 2025]** *ThinkPRM: Process Reward Model.* Working paper.

---

## 18 -- Collective Intelligence

**[Woolley et al., 2010]** *Evidence for a Collective Intelligence Factor in the Performance of Human Groups.* Science, 330(6004), 686--688.

**[Metcalfe, 1995]** *Metcalfe's Law.* Various analyses.

**[Reed, 1999]** *That Sneaky Exponential -- Beyond Metcalfe's Law.* Working paper.

**[Holland, 1995]** *Hidden Order: How Adaptation Builds Complexity.* Addison-Wesley.

**[Hayek, 1945]** *The Use of Knowledge in Society.* American Economic Review, 35(4), 519--530.

**[Arrow, 1962]** *Economic Welfare and the Allocation of Resources for Invention.* NBER.

**[Turner et al., 2024]** *Steering Language Models With Activation Engineering.* arXiv:2308.10248.

**[Zou et al., 2023]** *Representation Engineering: A Top-Down Approach to AI Transparency.* arXiv:2310.01405.

**[Hawkins, Ahmad & Cui, 2017]** *A Theory of How Columns in the Neocortex Enable Learning.* Frontiers in Neural Circuits.

**[Clay, Leadholm & Hawkins, 2024]** *The Thousand Brains Project.* arXiv.

**[Riedl, 2025]** *Emergent Coordination in Multi-Agent Language Models.* arXiv:2510.05174.
Brief annotation: Information-theoretic emergence measurement. Validates Collective architecture.

**[La Malfa et al., 2025]** *Large Language Models Miss the Multi-Agent Mark.* arXiv:2505.21298.

---

## 19 -- Regulatory Compliance

**[EU, 2024]** *EU AI Act.* Regulation (EU) 2024/1689.

**[SEC]** *Securities Exchange Act of 1934; Investment Advisers Act of 1940.* U.S. SEC.

**[CFTC]** *Commodity Exchange Act.* U.S. CFTC.

**[EU]** *MiFID II (Markets in Financial Instruments Directive).* Directive 2014/65/EU.

**[EU]** *GDPR (General Data Protection Regulation).* Regulation (EU) 2016/679.

**[US Congress, 1996]** *HIPAA (Health Insurance Portability and Accountability Act).* 1996.

**[US Congress, 2002]** *SOX (Sarbanes-Oxley Act).* 2002.

**[C2PA]** *Coalition for Content Provenance and Authenticity Standard.* c2pa.org.

**[Schrepel, 2024]** *The Trust Dilemma in Autonomous Agent Systems.* Stanford Law Review.

---

## 20 -- Cognitive Architectures

**[Sumers et al., 2023]** *Cognitive Architectures for Language Agents (CoALA).* arXiv:2309.02427.
Brief annotation: Decision cycle of planning then execution over modular memory (§4.6); the 9-step list is Roko's own. Roko's universal loop extends CoALA with verification and meta-cognition.

**[Sumers et al., 2024]** *Cognitive Architectures for Language Agents.* Transactions on Machine Learning Research.
Brief annotation: Extended CoALA treatment with updated cognitive architecture taxonomy.

**[Kahneman, 2011]** *Thinking, Fast and Slow.* Farrar, Straus and Giroux.

**[Kahneman & Tversky, 1979]** *Prospect Theory: An Analysis of Decision Under Risk.* Econometrica, 47(2), 263--292.

**[Kahneman, 1973]** *Attention and Effort.* Prentice-Hall.

**[Anderson, 1993]** *Rules of the Mind.* Lawrence Erlbaum Associates.

**[Laird, Newell & Rosenbloom, 1987]** *SOAR: An Architecture for General Intelligence.* Artificial Intelligence, 33(1), 1--64.

**[Sun, 2002]** *Duality of the Mind.* Lawrence Erlbaum Associates.

**[An, 2025]** *Cognitive Workspace: Active Memory Management for LLMs.* arXiv:2508.13171.
Brief annotation: Context window as cognitive workspace with read/write/evict operations.

**[Fountas et al., 2025]** *EM-LLM: Human-Inspired Episodic Memory for Infinite Context LLMs.* ICLR 2025. arXiv:2407.09450.

**[Abou Ali & Dornaika, 2025]** *Agentic AI: A Comprehensive Survey.* Artificial Intelligence Review, Springer.

**[Wu et al., 2025]** *Cognitive LLMs: Toward Human-Like Artificial Intelligence by Integrating Cognitive Architectures and Large Language Models for Manufacturing Decision-Making.* Neurosymbolic Artificial Intelligence (SAGE Publications).

**[Arunkumar V et al., 2025]** *Agentic Artificial Intelligence (AI): Architectures, Taxonomies, and Evaluation of Large Language Model Agents.* arXiv:2601.12560.
Brief annotation: Paradigm shift from symbolic to neural orchestration post-2022. Validates neural-first design.

**[Baars, 1988]** *A Cognitive Theory of Consciousness.* Cambridge University Press.

**[Franklin et al., 2014]** *LIDA: A Systems-level Architecture for Cognition, Emotion, and Learning.* IEEE Trans. Autonomous Mental Development, 6(1).

**[Laird, 2012]** *The Soar Cognitive Architecture.* MIT Press.

**[Anderson, 2007]** *How Can the Human Mind Occur in the Physical Universe?* Oxford University Press.

**[De Neys & Pennycook, 2019]** *Logic, Fast and Slow.* Current Directions in Psychological Science.

**[De Neys, 2018]** *Dual Process Theory 2.0.* Routledge.

**[Maytié et al., 2025]** *Multimodal Dreaming: A Global Workspace Approach to World Model-Based Reinforcement Learning.* arXiv:2502.21142.

**[Nakanishi et al., 2025]** *Hypothesis on the Functional Advantages of the Selection-Broadcast Cycle Structure: Global Workspace Theory and Dealing with a Real-Time World.* arXiv:2505.13969.

---

## 21 -- Mechanism Design

**[Vickrey, 1961]** *Counterspeculation, Auctions, and Competitive Sealed Tenders.* Journal of Finance, 16(1), 8--37.

**[Clarke, 1971]** *Multipart Pricing of Public Goods.* Public Choice, 11(1), 17--33.

**[Groves, 1973]** *Incentives in Teams.* Econometrica, 41(4), 617--631.

**[Milgrom, 2004]** *Putting Auction Theory to Work.* Cambridge University Press.

**[Duetting et al., 2024]** *Mechanism Design for Large Language Models.* ACM WWW Best Paper 2024. arXiv:2310.10826.

**[Nisan et al., 2007]** *Algorithmic Game Theory.* Cambridge University Press.

**[Nemhauser, Wolsey & Fisher, 1978]** *An Analysis of Approximations for Maximizing Submodular Set Functions.* Mathematical Programming, 14(1), 265--294.

**[Glickman, 1999]** *Parameter Estimation in Large Dynamic Paired Comparison Experiments.* J. Royal Statistical Society C, 48(3), 377--394.

**[Nasrulin et al., 2022]** *MeritRank: Sybil Tolerant Reputation.* arXiv:2207.09950.

**[Weyl, Ohlhaver & Buterin, 2022]** *Decentralized Society: Finding Web3's Soul.* SSRN.

**[Gesell, 1916]** *The Natural Economic Order.* 1916.

**[Ostrom, 1990]** *Governing the Commons.* Cambridge University Press.

**[Williamson, 1979]** *Transaction-Cost Economics.* Journal of Law and Economics.

**[Bakos & Brynjolfsson, 1999]** *Bundling Information Goods.* Management Science.

**[Yang et al., 2025]** *Agent Exchange: Shaping the Future of AI Agent Economics.* arXiv:2507.03904.

**[Tacchetti et al., 2024]** *Deep mechanism design: Learning social and economic policies for human benefit.* PNAS 2024.

**[Curry et al., 2024]** *Automated Mechanism Design Survey.* ACM SIGecom Exchanges, 22(2).

**[Zeng et al., 2025]** *Regularized Proportional Fairness Mechanism for Resource Allocation Without Money.* ICLR 2025. arXiv:2501.01111.

---

## 22 -- Protocol Standards

**[Bryan, 2024]** *ERC-8004: Agent Identity.* Ethereum EIPs.

**[Bryan, 2025]** *ERC-8001: Agent Coordination Framework.* Ethereum EIPs (Final).

**[Parikh & Ross, 2025]** *ERC-8033: Agent Council Oracles.* Ethereum EIPs (Draft).

**[Crapis et al., 2026]** *ERC-8183: Agentic Commerce Protocol.* Ethereum EIPs (Draft).

**[ERC-20]** *ERC-20: Token Standard.* Ethereum EIPs.

**[ERC-721]** *ERC-721: Non-Fungible Token Standard.* Ethereum EIPs.

**[ERC-4337, 2021]** *ERC-4337: Account Abstraction Using Alt Mempool.* Ethereum EIPs.

**[ERC-7683, 2024]** *ERC-7683: Cross Chain Intents.* Ethereum EIPs.

**[Coinbase & Cloudflare, 2025]** *x402: HTTP 402 Payment Required Protocol.* 2025.

**[EAS, 2024--2026]** *Ethereum Attestation Service.* attest.sh.

**[Uniswap Labs, 2022]** *Permit2: Signature-Based Token Approvals.* 2022.

**[Virtuals Protocol, 2025]** *Agent Commerce Protocol.* 2025.

**[Merkle, 1987]** *A Digital Signature Based on a Conventional Encryption Function.* CRYPTO '87, LNCS 293, 369--378.

**[Goldwasser, Micali & Rackoff, 1985]** *The Knowledge Complexity of Interactive Proof Systems.* STOC '85, 291--304.

**[Ben-Sasson et al., 2018]** *Scalable, Transparent, and Post-Quantum Secure Computational Integrity (STARKs).* Cryptology ePrint 2018/046.

**[Benet, 2014]** *IPFS -- Content Addressed, Versioned, P2P File System.* arXiv:1407.3561.
Brief annotation: Content-addressed P2P storage. Same content-addressing principle as BLAKE3 Signals.

**[Szabo, 1997]** *Formalizing and Securing Relationships on Public Networks.* First Monday, 2(9).

---

## 23 -- Generational and Evolutionary

**[Ray, 1991]** *An Approach to the Synthesis of Life.* Artificial Life II.

**[Lenski et al., 2003]** *The Evolutionary Origin of Complex Features.* Nature, 423.

**[Shuvaev et al., 2024]** *Encoding innate ability through a genomic bottleneck.* arXiv.

**[Bhoopchand et al., 2023]** *Learning few-shot imitation as cultural transmission.* 2023.

**[Mouret & Clune, 2015]** *Illuminating Search Spaces by Mapping Elites (MAP-Elites).* arXiv:1504.04909.

**[Hu et al., 2025]** *Automated Design of Agentic Systems (ADAS).* ICLR 2025.

**[GVU, 2024]** *Self-Improving AI Agents through Self-Play.* Working paper.

**[Dawkins, 1976]** *The Selfish Gene.* Oxford University Press.

**[Blackmore, 1999]** *The Meme Machine.* Oxford University Press.

**[Hull, 1988]** *Science as a Process.* University of Chicago Press.

**[Price, 1970]** *Selection and Covariance.* Nature, 227, 520--521.

**[Fisher, 1930]** *The Genetical Theory of Natural Selection.* Clarendon Press.

**[Taylor & Jonker, 1978]** *Evolutionary Stable Strategies and Game Dynamics.* Mathematical Biosciences, 40(1--2), 145--156.

**[Wright, 1932]** *The Roles of Mutation, Inbreeding, Crossbreeding, and Selection in Evolution.* Proc. Sixth International Congress on Genetics, 1, 356--366.

**[Hinton & Nowlan, 1987]** *How Learning Can Guide Evolution.* Complex Systems, 1.

---

## 24 -- 2025 Additions (Cross-Domain)

This section collects ~60 cross-domain papers from the 2024--2025 research frontier. Most are also cited in their primary domain sections above with full annotations. The entries below are listed for completeness and to mark them as part of the 2025 survey batch.

**[Anonymous, 2025]** *Agentic AI: Comprehensive Survey.* AI Review, Springer. (See 20.)

**[Wu et al., 2025]** *Cognitive LLMs.* SAGE Journals. (See 20.)

**[Arunkumar V et al., 2025]** *Agentic Artificial Intelligence (AI): Architectures, Taxonomies, and Evaluation of Large Language Model Agents.* arXiv:2601.12560. (See 20.)

**[An, 2025]** *Cognitive Workspace.* arXiv:2508.13171. (See 20.)

**[Pink et al., 2025]** *Episodic Memory Position Paper.* arXiv:2502.06975. (See 01.)

**[Riedl, 2025]** *Emergent Coordination.* arXiv:2510.05174. (See 04.)

**[Parfenova et al., 2025]** *Emergent Convergence.* arXiv:2512.00047. (See 04.)

**[Sudhakar, 2025]** *Multi-Agent Language Models Survey.* arXiv:2506.09331. (See 04.)

**[La Malfa et al., 2025]** *LLMs Miss Multi-Agent Mark.* arXiv:2505.21298. (See 04.)

**[Groetschla et al., 2025]** *AgentsNet.* arXiv:2507.08616. (See 04.)

**[Tran et al., 2025]** *Multi-Agent Collaboration Mechanisms.* arXiv:2501.06322. (See 04.)

**[Agashe et al., 2025]** *LLM-Coordination.* NAACL 2025. (See 04.)

**[Fontana et al., 2024]** *Nicer Than Humans.* arXiv:2406.13605. (See 04.)

**[Anonymous, 2024]** *Stigmergy PDE.* Royal Society A. (See 04.)

**[Anonymous, 2024]** *Automatic Design of Stigmergy.* Nature Comms Eng. (See 04.)

**[Starominski-Uehara, 2025]** *Stigmergy Facilitates Emergent Patterns in Academic Communication.* Research Square. (See 04.)

**[Rahimi et al., 2024]** *HDC Framework.* Journal of Big Data. (See 09.)

**[Hernández-Cano et al., 2024]** *Hyperdimensional computing with holographic and adaptive encoder.* Frontiers in AI. (See 09.)

**[Arbore et al., 2024]** *HPVM-HDC: A Heterogeneous Programming System for Accelerating Hyperdimensional Computing.* arXiv:2410.15179. (See 09.)

**[Cumbo & Chicco, 2025]** *HDC in Biomedical Sciences.* PMC. (See 09.)

**[Anonymous, 2025]** *Optimal HDC Representations.* OpenReview. (See 09.)

**[Dewulf et al., 2023]** *The Hyperdimensional Transform for Distributional Modelling, Regression and Classification.* Neural Computing and Applications. (See 09.)

**[Shafiei et al., 2025]** *DR-FREE.* Nature Communications 17. (See 16.)

**[Prakki, 2024]** *Active Inference for Self-Organizing Multi-LLM Systems: A Bayesian Thermodynamic Approach to Adaptation.* arXiv:2412.10425. (See 16.)

**[van de Laar et al., 2024]** *Synthetic Active Inference Agents Part II.* arXiv:2306.02733. (See 16.)

**[Anonymous, 2024]** *FEP in Neural Language Models.* CEUR-WS. (See 16.)

**[Zall et al., 2025]** *Agents with Emotional Intelligence.* arXiv:2511.20657. (See 02.)

**[Hegde & Jayalath, 2025]** *Emotions in the Loop.* arXiv:2505.01542. (See 02.)

**[Ravindran, 2025]** *CosmoCore.* arXiv:2510.18895. (See 03.)

**[Fabiano, 2025]** *Affective Privacy Regulations.* arXiv:2509.20153. (See 02.)

**[Hu et al., 2025]** *Memory in the Age of AI Agents.* arXiv:2512.13564. (See 01.)

**[Du et al., 2025]** *Rethinking Memory in LLM Agents.* arXiv:2505.00675. (See 01.)

**[Du, 2026]** *Memory for Autonomous LLM Agents.* arXiv:2603.07670. (See 01.)

**[Behrouz et al., 2025]** *Language Models Need Sleep.* OpenReview. (See 03.)

**[Tutuncuoglu, 2025]** *NeuroDream.* SSRN:5377250. (See 03.)

**[Fang et al., 2025]** *LightMem.* arXiv:2510.18866. (See 03.)

**[Xie, 2025]** *SleepGate.* arXiv:2603.14517. (See 03.)

**[Honda et al., 2025]** *Human-Like Remembering and Forgetting in LLM Agents: An ACT-R-Inspired Memory Architecture.* HAI 2025. (See 01.)

**[Dalrymple et al., 2024]** *Towards Guaranteed Safe AI.* arXiv:2405.06624. (See 08.)

**[Sbai, 2025]** *Model Checking DNNs.* Frontiers in CS. (See 08.)

**[VNN-COMP, 2024]** *Neural Network Verification Competition.* 2024. (See 08.)

**[Anonymous, 2025]** *Formal Methods in Robot Policy Learning.* OpenReview. (See 08.)

**[Anonymous, 2025]** *TDA Beyond PH.* AI Review, Springer. (See 12.)

**[Anonymous, 2025]** *PH Anomaly Detection.* OpenReview. (See 12.)

**[Liu et al., 2024]** *Multivariate Time-Series Anomaly Detection based on Enhancing Graph Attention Networks with Topological Analysis.* arXiv:2408.13082. (See 12.)

**[Anonymous, 2025]** *TDA Change Points.* Systems 13(10). (See 12.)

**[Anonymous, 2025]** *PH-ML Bridge.* Scientific Reports. (See 12.)

**[AEX, 2025]** *Agent Exchange.* arXiv:2507.03904. (See 21.)

**[Duetting et al., 2024]** *Mechanism Design for Large Language Models.* WWW Best Paper. (See 21.)

**[Tacchetti et al., 2024]** *Deep mechanism design: Learning social and economic policies for human benefit.* PNAS. (See 21.)

**[Anonymous, 2024]** *AMD Survey.* SIGecom Exchanges. (See 21.)

**[Anonymous, 2025]** *SAMULE.* EMNLP 2025. (See 06.)

**[Ozer et al., 2025]** *MAR.* arXiv:2512.20845. (See 06.)

**[Kang et al., 2025]** *Self-Evolving LLMs.* arXiv:2509.18133. (See 06.)

**[Bell et al., 2025]** *Continual Learning Survey.* arXiv:2506.03320. (See 06.)

---

## 25 -- Research to Runtime

This section describes a target-state pipeline for translating academic citations into tested runtime heuristics: Paper -> Claim -> Heuristic -> Trial -> Calibration. See the gist for the full Rust data shapes and replication contract format.

**Starter Kit (foundational papers whose claims anchor existing architectural primitives):**

**[Kanerva, 2009]** (See 09.)

**[Friston, 2010]** (See 16.)

**[Woolley et al., 2010]** (See 18.)

**[Sutton & Barto, 2018]** *Reinforcement Learning: An Introduction.* 2nd ed. MIT Press.

**[Auer et al., 2002]** *Finite-time Analysis of the Multiarmed Bandit Problem.* Machine Learning, 47(2--3), 235--256.

**[Hanson, 2003]** *Combinatorial Information Market Design.* Information Systems Frontiers, 5(1), 107--119.

**[Axelrod, 1984]** *The Evolution of Cooperation.* Basic Books.

**[Janis, 1972]** *Victims of Groupthink.* Houghton Mifflin.

**[Clark, 2013]** (See 12.)

**[Gesell, 1916]** (See 21.)

**[Ostrom, 1990]** (See 21.)

**[Weick, 1995]** *Sensemaking in Organizations.* SAGE Publications.

---

## 26 -- Harness Engineering (2026)

New section covering the 2026 harness engineering research wave.

**[Lee et al., 2026]** *Meta-Harness: End-to-End Optimization of Model Harnesses.* arXiv:2603.28052.
Brief annotation: Core thesis paper. The 6x harness gap its §1 quotes is SWE-bench Mobile's result (Tian et al. 2026), not its own. A coding-agent proposer reads the code, scores and execution traces of earlier harness candidates from a filesystem, proposes new harnesses, evaluates them and iterates (§3). (See also 06, 14.)

**[Pan et al., 2026]** *Natural-Language Agent Harnesses.* arXiv:2603.25723.

**[Kapoor et al., 2026]** *HAL: A Holistic Agent Leaderboard.* ICLR 2026.

**[Cemri et al., 2025]** *Why Do Multi-Agent LLM Systems Fail?* arXiv:2503.13657.
Brief annotation: Systematic catalogue of multi-agent failure modes. Informs harness failure detection.

**[Fabiano et al., 2025]** *SOFAI: A Multi-Component Cognitive Architecture for Intelligent Systems.* npj Artificial Intelligence.

**[Liu et al., 2024]** *Agent Design Pattern Catalogue.* arXiv:2405.10467.

**[Google Cloud, 2025]** *Eight Multi-Agent Design Patterns.* InfoQ.

**[Song et al., 2025]** *Agent Data Protocol (ADP).* arXiv:2510.24702.

**[Wei et al., 2025]** *Agent.xpu: Efficient Scheduling of Agentic LLM Workloads on Heterogeneous SoC.* arXiv:2506.24045.

**[Gandhi et al., 2024]** *BudgetMLAgent: A Cost-Effective LLM Multi-Agent system for Automating Machine Learning Tasks.* AIMLSystems 2024.

---

## 27 -- Agent Benchmarks and Evaluation (2025--2026)

**[Jimenez et al., 2024]** *SWE-bench: Can Language Models Resolve Real-World GitHub Issues?* ICLR 2024.

**[Liu et al., 2024]** *AgentBench: Evaluating LLMs as Agents.* ICLR 2024. arXiv:2308.03688.

**[Kapoor et al., 2026]** *HAL: A Holistic Agent Leaderboard.* ICLR 2026.

**[Singh et al., 2025]** *The Leaderboard Illusion.* NeurIPS.

**[Bailey et al., 2015]** *PBO: Probability of Backtest Overfitting.* Working paper.

**[Yao et al., 2024]** *tau-bench: A Benchmark for Tool-Agent-User Interaction in Real-World Domains.* arXiv:2406.12045.

**[TheAgentCompany, 2024]** *Benchmarking LLM Agents on Consequential Real World Tasks.* arXiv:2412.14161.

**[Wang et al., 2025]** *Benchmarking Tool-Using LLM Agents.* arXiv:2508.20453.

**[Patil et al., 2025]** *BFCL: Berkeley Function Calling Leaderboard.* ICML 2025.

**[Yu et al., 2025]** *WildToolBench: Benchmarking LLM Tool-Use in the Wild.* ICLR 2026. arXiv:2604.06185.

**[Shahul Es et al., 2024]** *RAGAS: Automated Evaluation of RAG.* EACL 2024.

**[Saad-Falcon et al., 2024]** *ARES: Automated Evaluation Framework for RAG.* NAACL 2024.

**[Gibson, 1979]** *The Ecological Approach to Visual Perception.* Houghton Mifflin.

**[Dawson et al., 2025]** *AIRTBench: Measuring Autonomous AI Red Teaming.* arXiv:2506.14682.

---

## 28 -- Process Reward Models (2025--2026)

**[Lightman et al., 2024]** *Let's Verify Step by Step.* arXiv:2305.20050.
Brief annotation: Step-level verification outperforms outcome-only verification. (See 17.)

**[Song et al., 2025]** *Mind the Gap: Examining the Self-Improvement Capabilities of Large Language Models.* ICLR 2025.

**[Xi et al., 2025]** *AgentPRM: Agent Process Reward Model.* arXiv:2511.08325. WWW 2026.
Brief annotation: Continuous progress signals via TD estimation + GAE. over 8x more compute-efficient than baseline reward models (§4.2). Target for gate upgrade.

**[Agrawal et al., 2026]** *GEPA: Reflective Prompt Evolution.* ICLR Oral 2026. arXiv:2507.19457.

**[Mukhal et al., 2025]** *ThinkPRM: Process Reward Model with Thinking Traces.* Working paper.

**[Krsteski et al., 2026]** *Messier: A High-Resolution Corpus for Cross-Benchmark Agent Evaluation.* arXiv:2607.25891.

**[Song et al., 2026]** *PACE: A Proxy for Agentic Capability Evaluation.* arXiv:2607.02032.

**[Jin et al., 2025]** *Search-R1.* 2025. arXiv:2503.09516.

**[Xiong et al., 2025]** *RAG-Gym.* 2025.

**[Wang et al., 2023]** *Self-Consistency Improves Chain of Thought.* ICLR 2023.

---

## 29 -- Forgetting and Memory Governance (2025--2026)

**[Richards & Frankland, 2017]** *The Persistence and Transience of Memory.* Neuron, 94(6).

**[Davis & Zhong, 2017]** *The Biology of Forgetting.* Neuron, 95(3).

**[Hardt, Nader & Nadel, 2013]** *Decay happens: the role of active forgetting in memory.* Trends in Cognitive Sciences, 17(3).

**[Xiong et al., 2025]** *How Memory Management Impacts LLM Agents: An Empirical Study of Experience-Following Behavior.* arXiv:2505.16067.

**[Xie, 2025]** *SleepGate: Learning to Forget.* arXiv:2603.14517.

**[Lu et al., 2026]** *FluxMem: Adaptive Memory Structure Selection via Beta Mixture Model.* arXiv:2602.14038.

**[Simsek, 2026]** *Memory Worth: Outcome-Grounded Forgetting Metric.* arXiv:2604.12007.
Brief annotation: Principled alternative to time-based decay. Outcome-grounded forgetting.

**[FadeMem, 2026]** *FadeMem: Validates Ebbinghaus-Based Decay.* arXiv:2601.18642.
Brief annotation: Empirical validation of Ebbinghaus-based decay curves for LLM agents. Supports roko-neuro's existing approach.

**[Liu et al., 2026]** *MemPro: Agentic Memory Systems as Evolvable Programs.* arXiv:2606.00619.
Brief annotation: Self-improving memory pipelines. Aspirational target for memory system auto-improvement.

**[Ebbinghaus, 1885]** *Uber das Gedachtnis.* Leipzig.

**[Honda et al., 2025]** *Human-Like Remembering and Forgetting in LLM Agents: An ACT-R-Inspired Memory Architecture.* HAI 2025.

**[Li et al., 2024]** *Revisiting Catastrophic Forgetting in LLM Tuning.* ACL EMNLP Findings.

**[Wang et al., 2025]** *Mechanistic Analysis of Catastrophic Forgetting in LLMs During Continual Fine-tuning.*

**[Shi et al., 2025]** *Continual Learning of Large Language Models: A Comprehensive Survey.* ACM CSUR.

---

## 30 -- Agent Deployment and Production (2025--2026)

**[Nygard, 2007]** *Release It! Design and Deploy Production-Ready Software.* Pragmatic Bookshelf.

**[Sculley et al., 2015]** *Hidden Technical Debt in Machine Learning Systems.* NeurIPS.

**[Fowler, 2005]** *Event Sourcing.* martinfowler.com.

**[Mohan et al., 1992]** *ARIES: A Transaction Recovery Method.* ACM TODS, 17(1), 94--162.

**[Shapiro et al., 2011]** *Conflict-free Replicated Data Types.* SSS 2011.

**[Kleppmann & Beresford, 2017]** *A Conflict-free Replicated JSON Datatype.* IEEE TPDS, 28(10), 2733--2746.

**[O'Connor et al., 2020]** *BLAKE3: One Function, Fast Everywhere.* blake3.io.

**[Nakamoto, 2008]** *Bitcoin: A Peer-to-Peer Electronic Cash System.* 2008.

**[Garcia-Molina & Salem, 1987]** *Sagas.* ACM SIGMOD 1987.

**[Gray & Reuter, 1992]** *Transaction Processing: Concepts and Techniques.* Morgan Kaufmann.

**[Hewitt, Bishop & Steiger, 1973]** *A Universal Modular ACTOR Formalism for Artificial Intelligence.* IJCAI.

**[van der Aalst, 1997]** *Verification of Workflow Nets.* Application and Theory of Petri Nets, LNCS 1248.

**[van der Aalst, 1998]** *The Application of Petri Nets to Workflow Management.* J. Circuits, Systems and Computers, 8(1), 21--66.

**[Blumofe & Leiserson, 1999]** *Scheduling Multithreaded Computations by Work Stealing.* JACM, 46(5), 720--748.

**[Dean & Ghemawat, 2008]** *MapReduce: Simplified Data Processing on Large Clusters.* Communications of the ACM, 51(1), 107--113.

**[Hammer et al., 2014]** *Adapton: Composable, Demand-Driven Incremental Computation.* PLDI 2014.

**[Mokhov, Mitchell & Peyton Jones, 2018]** *Build Systems a la Carte.* ICFP 2018.

**[Topcuoglu, Hariri & Wu, 2002]** *Performance-effective Task Scheduling for Heterogeneous Computing (HEFT).* IEEE TPDS, 13(3), 260--274.

**[Ousterhout, 2013]** *Sparrow: Distributed, Low Latency Scheduling.* SOSP 2013.

**[MITRE ATLAS, 2025]** *ATLAS v5.1.0: 16 Tactics, 84 Techniques, 14 Agentic AI Attack Patterns.* atlas.mitre.org.

**[Horal et al., 2025]** *RedTWIZ: Diverse LLM Red Teaming via Adaptive Attack Planning.* Amazon Science.

**[CMU SEI, 2025]** *What Can Generative AI Red-Teaming Learn from Cyber Red-Teaming?* 2025.

**[Cho, Ruberto & Terragni, 2025]** *Metamorphic Testing of Large Language Models for Natural Language Processing.* ICSME 2025. arXiv:2511.02108.

**[Cho & Terragni, 2025]** *LLMORPH: Automated Metamorphic Testing of Large Language Models.* ASE 2025 Demo. arXiv:2603.23611.

**[Molina et al., 2025]** *Test Oracle Automation in the Era of LLMs.* ACM TOSEM. DOI:10.1145/3715107.

**[Fang et al., 2025]** *A Comprehensive Survey of Self-Evolving AI Agents.* arXiv:2508.07407.

**[Gao et al., 2025]** *A Survey of Self-Evolving Agents: What, When, How, and Where to Evolve on the Path to Artificial Super Intelligence.* GitHub: EvoAgentX.

---

## Additional References (Category Theory, Software, Scheduling)

**[Milewski, 2014]** *Category Theory for Programmers.* bartoszmilewski.com.

**[Seemann, 2017]** *From Design Patterns to Category Theory.* blog.ploeh.dk.

**[Clarke et al., 2020]** *Profunctor Optics: A Categorical Update.* arXiv:2001.07488.

**[Gonzalez, 2012]** *The Functor Design Pattern.* haskellforall.com.

**[Sacerdoti, 1974]** *Planning in a Hierarchy of Abstraction Spaces (ABSTRIPS).* Artificial Intelligence, 5(2), 115--135.

**[Erol, Hendler & Nau, 1994]** *HTN Planning: Complexity and Expressivity.* AAAI 1994.

**[Fox et al., 2006]** *Plan Stability: Replanning versus Plan Repair.* ICAPS 2006.

**[desJardins et al., 1999]** *A Survey of Research in Distributed, Continual Planning.* AI Magazine, 20(4), 13--22.

**[Gerevini et al., 2003]** *Planning through Stochastic Local Search (LPG).* JAIR, 20, 239--290.

**[Kahn, 1962]** *Topological Sorting of Large Networks.* Communications of the ACM, 5(11), 558--562.

**[Gamma et al., 1994]** *Design Patterns: Elements of Reusable Object-Oriented Software.* Addison-Wesley.

**[Sha, Rajkumar & Lehoczky, 1990]** *Priority Inheritance Protocols.* IEEE Trans. Computers, 39(9), 1175--1185.

**[Wooldridge, 2009]** *An Introduction to MultiAgent Systems.* Wiley.

**[Tomasello, 2014]** *A Natural History of Human Thinking.* Harvard University Press.

---

## Additional References (Routing, 2025--2026)

**[Zhang et al., 2025]** *Router-R1: Teaching LLMs Multi-Round Routing and Aggregation via Reinforcement Learning.* NeurIPS 2025. arXiv:2506.09033.

**[Qian et al., 2025]** *xRouter: Training Cost-Aware LLMs Orchestration System via Reinforcement Learning.* Salesforce. arXiv:2510.08439.

**[Song et al., 2025]** *IRT-Router: Effective and Interpretable Multi-LLM Routing via Item Response Theory.* ACL 2025. arXiv:2506.01048.

**[Ding et al., 2025]** *BEST-Route: Adaptive LLM Routing with Test-Time Optimal Compute.* ICML 2025. arXiv:2506.22716.

**[Dekoninck et al., 2025]** *A Unified Approach to Routing and Cascading for LLMs.* arXiv:2410.10347.

**[Li, 2025]** *Rethinking Predictive Modeling for LLM Routing: When Simple kNN Beats Complex Learned Routers.* arXiv:2505.12601.

**[Panda et al., 2025]** *PILOT: Preference-Prior Informed LinUCB.* arXiv:2508.21141.

**[Fernandez et al., 2025]** *RADAR: IRT + Multi-Objective Optimization.* arXiv:2509.25426.

**[Varshney & Surla, 2026]** *LLM Router: Rethinking Routing with Prefill Activations.* arXiv:2603.20895.

**[Zhou et al., 2022]** *Mixture-of-Experts with Expert Choice Routing.* arXiv:2202.09368.

**[Li et al., 2010]** *A Contextual-Bandit Approach to Personalized News Article Recommendation (LinUCB).* WWW 2010.

**[Wang et al., 2024]** *Mixture-of-Agents Enhances Large Language Model Capabilities (MoA).* arXiv:2406.04692. ICLR 2025.

---

## Additional References (Gossip, Knowledge Graphs, Temporal)

**[Leitao et al., 2007]** *HyParView: A Membership Protocol for Reliable Gossip-Based Broadcast.* DSN 2007.

**[Leitao et al., 2007]** *PlumTree: Epidemic Broadcast Trees.* SRDS 2007.

**[Fanti et al., 2018]** *Dandelion++: Lightweight Cryptocurrency Networking with Formal Anonymity Guarantees.* ACM SIGMETRICS 2018.

**[Rasmussen et al., 2025]** *Zep/Graphiti: Temporal KG Architecture for Agent Memory.* arXiv:2501.13956.

**[Lin et al., 2025]** *Temporal Reasoning with Large Language Models Augmented by Evolving Knowledge Graphs.* arXiv:2509.15464.

**[Anonymous, 2024]** *Chain of History: Learning and Forecasting with LLMs for Temporal Knowledge Graph Completion.* arXiv:2401.06072.

---

## Additional References (Compression, Context Management)

**[Mehta, 2025]** *Beyond Accuracy: A Multi-Dimensional Framework for Evaluating Enterprise Agentic AI Systems.* arXiv:2511.14136.
Brief annotation: Proposes CLEAR (Cost, Latency, Efficacy, Assurance, Reliability); optimizing for accuracy alone yields agents 4.4-10.8x more expensive than cost-aware alternatives with comparable performance.

**[Han et al., 2025]** *TALE Framework.* ACL Findings 2025. arXiv:2412.18547.

**[Li et al., 2025]** *SelfBudgeter.* arXiv:2505.11274.

**[Joren et al., 2025]** *Sufficient Context: A New Lens on Retrieval Augmented Generation Systems.* ICLR 2025. arXiv:2411.06037.

**[Jin et al., 2025]** *Long-context LLMs with RAG.* ICLR 2025. arXiv:2410.05983.

**[Chowdhury, 2025]** *Lost in the Middle at Birth.* arXiv:2603.10123.

**[Hsieh et al., 2024]** *Found in the Middle: Positional Bias Calibration.* ACL Findings 2024. arXiv:2406.16008.

**[Jiang et al., 2024]** *LongLLMLingua: Accelerating and Enhancing LLMs in Long Context Scenarios via Prompt Compression.* ACL 2024. arXiv:2310.06839.

**[Yu et al., 2025]** *Sequential-NIAH: A Needle-In-A-Haystack Benchmark for Extracting Sequential Needles from Long Contexts.* arXiv:2504.04713.

**[Guo & Vosoughi, 2024]** *Serial Position Effects of Large Language Models.* arXiv:2406.15981.

---

## Additional References (Miscellaneous)

**[Hewitt et al., 1973]** *A Universal Modular ACTOR Formalism.* IJCAI. (See 30.)

**[Lu et al., 2024]** *MorphAgent: Empowering Agents through Self-Evolving Profiles and Decentralized Collaboration.* arXiv:2410.15048.

**[Li, 2025]** *When Single-Agent with Skills Replace Multi-Agent Systems.* arXiv:2601.04748.

**[Gao et al., 2025]** *SkillReducer: Optimizing LLM Agent Skills for Token Efficiency.* arXiv:2603.29919.
Brief annotation: 86% pass rate across 600 skills via delta-debugging methodology.

**[Xu, 2025]** *Agentic Metacognition: Designing a "Self-Aware" Low-Code Agent for Failure Prediction and Human Handoff.* arXiv:2509.19783.

**[Murray]** *Analysing Object-Capability Security.* Oxford.

**[Tenuo, 2025]** *Tenuo: Cryptographic Capability Warrants for AI Agents.* tenuo.dev.

**[Lindsey, 2025]** *Emergent Introspective Awareness in Large Language Models.* Transformer Circuits Team.

**[Kulkarni et al., 2014]** *Logical Physical Clocks and Consistent Snapshots (HLC).* OPODIS 2014.

**[Loro, 2024]** *Loro: Reimagining State Synchronization for Local-First Software.* loro.dev.

**[Salsa]** *Salsa: Incremental Computation for rust-analyzer.* github.com/salsa-rs/salsa.

**[Rocklin, 2015]** *Dask: Parallel Computation with Blocked Algorithms and Task Scheduling.* SciPy 2015.

**[Karypis & Kumar, 1998]** *METIS: A Fast and High Quality Multilevel Scheme for Partitioning Irregular Graphs.* SIAM J. Sci. Comput., 20(1), 359--392.

**[Daian et al., 2020]** *Flash Boys 2.0: Frontrunning in Decentralized Exchanges.* IEEE S&P 2020.

**[Qin et al., 2022]** *Quantifying Blockchain Extractable Value.* IEEE S&P 2022.

**[Babel et al., 2023]** *Clockwork Finance: Automated Analysis of Economic Security in Smart Contracts.* IEEE S&P 2023.

**[Grieco et al., 2020]** *Echidna: Effective, Usable, and Fast Fuzzing for Smart Contracts.* ISSTA 2020.

**[Mossberg et al., 2019]** *Manticore: A User-Friendly Symbolic Execution Framework for Binaries and Smart Contracts.* ASE 2019.

**[Angelopoulos & Bates, 2023]** *Conformal Prediction: A Gentle Introduction.* Foundations and Trends in ML.

**[Killick, Fearnhead & Eckley, 2012]** *Optimal Detection of Changepoints (PELT).* JASA, 107(500), 1590--1598.

**[MacLean, Ziemba & Blazenko, 1992]** *Growth Versus Security in Dynamic Investment Analysis.* Management Science, 38(11), 1562--1585.

**[Busseti, Ryu & Boyd, 2016]** *Risk-Constrained Kelly Gambling.* Journal of Investing, 25(3), 118--134.

---

> **Total**: 440+ unique entries across 31 topic sections covering evolutionary biology,
> neuroscience, cognitive psychology, computer science, machine learning, philosophy,
> economics, mechanism design, cybernetics, active inference, HDC, DeFi, regulatory
> compliance, and agent engineering. Every entry links to the Roko subsystem it informs.
>
> For per-chapter bibliographies, see the `## References` sections in each v3 chapter.
> For the Research-to-Runtime pipeline that tests these citations against live deployment
> data, see section 25 and the depth file at `docs/v3/depth/25-research-to-runtime/`.
