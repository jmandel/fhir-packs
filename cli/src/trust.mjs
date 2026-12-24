// Pure-Node cryptographic & strict JSON trust verifier implementing COMPOSABLE-PACK-SPEC §4.
// Uses native Node `crypto` Ed25519 + SHA-256 and `blake3.mjs` for `.b3tree` root checks.

import { createHash, createPublicKey, verify as ed25519Verify } from 'node:crypto';
import { verifyB3Tree } from './blake3.mjs';

const FRAME_PREFIX = Buffer.from('FHIR-PACK/v1', 'ascii');
export const ROLE_DESCRIPTOR = 1;
export const ROLE_LOCK = 2;
export const ROLE_REGISTRY_HEAD = 3;
export const ROLE_REGISTRY_SNAPSHOT = 4;
const SIG_LEN = 96;
const MAX_LOCK_BYTES = 16 * 1024 * 1024;
const MAX_DESCRIPTOR_BYTES = 64 * 1024;
const MAX_JS_SAFE_INT = Number.MAX_SAFE_INTEGER;
const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

/**
 * Default pinned M1 generic WASM engine SHA-256 (`fhir-validator.wasm`).
 */
export const DEFAULT_PINNED_ENGINE_SHA =
  'd23c5f0dbecdb5bc96828f8218720d16656c6156d3fd0488a089cf823076e19f';

/**
 * Pinned out-of-band default trust store supplied by the host (never bootstrapped from
 * the untrusted registry per M1-ABI §1). Authorizes both `stable` M1 registry heads and
 * legacy `v1` signed locks under the pinned engine SHA.
 */
export const DEFAULT_TRUST_STORE = Object.freeze({
  "schema": "fhir-trust-store/1",
  "pinnedEngineSha": "d23c5f0dbecdb5bc96828f8218720d16656c6156d3fd0488a089cf823076e19f",
  "leafSigners": [
    {
      "keyId": "48e799f98e2299510f50fd715233d12e4bf50f83b1e87d8140759764601017f7",
      "algorithm": "ed25519+ml-dsa-65",
      "publicKeyHex": "1328f58fad0f670d55d30fdf1780e9519ee89aa77304b95ad613f6be0fc25da4",
      "mlDsa65PublicKeyHex": "7115d41ae752c1036cdbf38a211eb5af17d39281d3d09aa723a21d19094963e6e5af20f202785195379ba9251f489e6bc4e09c23cb41f73389bc398e0cb3be27cbf45f80012449d0dbe4e08a3b8390c2bec0003e19c53a84594afd36d4ea674621a8a132bf3f289aeafa0eb3321188ed795eceac9fef0f3b99fdf05776b9b1c818c0ffbead15ac8e1b7bc36b2064358d8fd691711867a0033e5f3a62d52e8dd2a3267643711655ae5c01782f811cd939a607b1c6cd5ff762c2e1338c72b50310634ec106c1d909d44b7e7f9a642cf42f1a688e27f9e2c6ebdfcc7a1f173f9910b1e88d86b70be79361b8072db9afeaea315652642ad4ce3a7635a19b1b4bb22fa73fc4fabf31bd0b3375668c58caa79e6641d13ca04425a90bebf1dae1f8777822e3d5ad47603bb931e149257334b634b00bb0ebff9786958d5fbac452c860a4a7ea81fcaf4c30bb5a1be6b892b687e9a18d27a425acbcc86574bfb270cf62b25702ec12a12f0fdd06a5dcf9647d9b0750d22fa49071e9448159c313c7ef2cdb116c8f278286fd8c41042d2049693b962d286fd0e553bfb0f33035c804a99841f3bb7fa492cd583509b92518842d2dfd1a0d84c5d83fd126501dab8aa6f30c271343a1ae47d184857657cf4ebd43e2a9e8412f3bcfdb49c852e66740f5ce0b13702e8ae3cfbb49d4b43bc565ec0d780731b12621a8a7118f7c97c2e0481ff8877026b91b4972c3e0c7da9cbf5f2c5f47b4ee4874c95f617622142549e2cfed7f1a4a41f4c4c277525d60f9321f0fad3800e6162aaaf41069739543909abaf4fc92e08aaf92ce24f16327ff78395ff588c914e85546f3a5e28aa0038a1d92355af86b397b75dc9088d521d1bb1aa2a635fd01185b6a735077eadcbf90b91bffb4afdd83a5f49737cffdb25bf3beb78a42cf3606e08b23e2cd126b8fc3a0a46fa3b9b77e076e725fc6ab842d31fcc32ec95cc47ed8204967f5ca57cc640725bd5e86a9b18a6d02cfcb9dde49a1088a44a8ec716f8ff3b65ed6b492851d8ce445efe60a71dafe858cdfea40ef6ccc50de5d830280b4b2adde88ec95e7260b2464a05ea0a99d6a95e7e04b948be7acb8a8410f8151e8be7a0a3a4bee7ec6168765ddcd8cfd8275fb2a6728b6b1623c219b523c3071516409d9536b66504f44c75e6a5e03af57146d22ff1047251bf8f19d50cbb51ad640f1162aa8fe1f1357802b9dc92ed735025bac33906694c4f0fd204541a6f326f769425430c7c2bd9750db227c9fcda87f2a3aea2e477f830a25dd764eea2f4b96cbc483cb3686338a17cbc1e207e97820c2b5815f2e4829ebfe7093090451a9f7ef28b7dd520099e0f9069f2cd065972d417dd7be32eaaf01cc58b3f3676c8187f2c172adc222223533ba5a28bc9b46310aedb80cd46dcc4cb01106ff8046d213265bcd051e287a39a37b66f569e04d07d3caf58ccc743dfcf526217a4768492635bd016a081eb8aea64bf87d119c1e51d6518c8342da89ad6e45184a129ba4df0aea555530ecff4ca8d9d55260ed9ee8081e1475dd4b592331f1479fc7a1c714fa9f8df6cb33ecae3395fae63f1855a5d5e23ff2e34ce48af4bf62bd1882562b3778e2b41468cbbdd819de8e13c854269bc37ee4de12da526674a29d5987290b08ffd6831301054a8d23af1b50ccdb4c9b8f1d1227b0192a4a2b9a06f9516181d7bd2a0d5ae050fe3244cefd0e825ee3548c7af1a428eaa79d6f0a6fb5c00fe89f65983cec12313efd645fd1bee84a28d6fedf900a0a8e64f2d4f7151c684fcbd1c1417bafec24bef267c704e179192ab3b443fe427272db3cd18fdca969929482b5ab44a6f61891d2e0c0e2fab9568c848905793085454b56cbb91813872cba7fa7fc0af4d7e648a433c3b032926f8fa088aaf9ae40a8a97a486de47d9e1aa2788b8f2dd30bf420c19327f126356b0ef62be948c46d39e924335993858868bcb1178f4ef9d6f2f61d35285796b8248ad60716ad17d2248b16de4dad39c8aaf3c2014001494d4293c7aabc30b20acc59b782e48410596984793546e392e27689a9e901bacfb6868e9dfb7424da7b0d75d183edcf0905c7a8de902eb82850b94896af8bb73aef5a5cfe55ac0038d8199ed6c9f132d3c533b2572e5dae89761e29cbb1c91f489d2a27859a0f4c3e62d5f96f6240b41c6603128f182b18cf0599d789fe6330eb84c893ffb3e787e8f4b2836889dcd0fb3ef305bc1f41bd99f090e5b9f43cdab74b2c05fb9b5462828e4d4f15b42c40fcd399845bfc83aa9bf16e84e1325d7d23e84f1ffd426dc3cbdcba17029f3e439150bae4be408b683fb498729928fd344fe591d90ab925aa8884dc6bd8e0ca8f52a544775dccb2834bb54fe3c3ea10f6af6c3b68cab8eb7ffb3419d684152d63421983b705aeef6d38a8096523ffd6cb825385d87da5add3a2e5b7c977e01b26dc4e278ec2e19d0a2eb366fec677fb33b77a5a80f14dd7ddec01bc99053706db217e2175d77d8ac020f24a094991c3902fbd6f83ca9c261c9bb32372127a3a3aec1b0285e56dddf40f8b96c8910a7ad3e144de12b1343c6b57188afa81e93859783152c6e374b41b3a8bab4a8cba36b6f68a316437889da55ee9f104b0781df5a07e354aadc31fde9bd254ee7845018c84622f86e8e67c6553e9125a68abaa2ad953859425f887e12a932f38dcbc4b8e7b4199a00bc9c67bc2669719863eb6d59d0fc1bfd608e633aed476a2a2f495b4823e9c059fcad8",
      "allowedFormats": [
        "fhir-pkg-leaf/v1",
        "tx-terminology/1"
      ],
      "allowedIds": [
        "*"
      ],
      "allowedSystems": [
        "http://snomed.info/sct",
        "http://loinc.org",
        "http://www.nlm.nih.gov/research/umls/rxnorm",
        "http://hl7.org/fhir/sid/ndc",
        "http://id.who.int/icd/release/11/mms",
        "http://id.who.int/icd/release/11/icf",
        "http://id.who.int/icd/entity",
        "http://fdasis.nlm.nih.gov",
        "https://fhir-terminology.ohdsi.org",
        "http://www.ama-assn.org/go/cpt"
      ],
      "allowedRights": [
        "hl7-cc0",
        "byo-restricted",
        "merged-benchmark-control"
      ],
      "notBefore": 1700000000,
      "notAfter": 1900000000,
      "revoked": false
    }
  ],
  "composers": [
    {
      "keyId": "7f08cbae0ccd50755e7ec64e395635ca0d51c464246b2ba12f896e3a3f64b9a8",
      "algorithm": "ed25519+ml-dsa-65",
      "publicKeyHex": "f6fc2c2dd32beba1c50792ca173c4a8efeec14cc7bfc1cfa609d044bdb27331e",
      "mlDsa65PublicKeyHex": "298f6806fa66a416b9d45ffd65c5239560da68b4f1b3980be4f18cd52f864cd31a555826874f4f2e3f7919323f666ba1a699c56e292e712d6de2e00f7c49ada2b929c8f75efe500ce59b737e225157d9450b946052d3504327fb25cd612e1d6d5337990bb16431495853d09cedb3372145dd28b0a6e6cec336e82305292bba371f5572179f1f4d31915eb96b0e88686920cf0b0e4b9db4c294d920d25a2f0ec747b1d2dd25a890b75a1811b9aa08eae5c92f7e79a68b553e2b1a1c1c541515db705efc1773b8926e54b08b4cf105bc6fcc7194d26306042feaed6e45951f727a4f846db1e250fb75811eeb856835b222bcd261c55691ec067e26340a0af4ab14bfbb886a464b548c525c1083612a78c579c1173c07eafb09deb74c4c780856c336943aacd3741268d2cc4c01d613b56cb1670ed8895e43c978c221168804b4fbe679c70b29414a4b196a1b8ade24617d445f32a58af425ee3929ad4aebcdf6fe6dbc2d252b757c64b3f50f356ddc731c93ae9c70288653441074e8e4ae6dbb9bfce57dcf5bf7f8b0914e8270fd6d0b2219a70b37d055c795c58d77098cb03faefa4b280e5097b2cb42907dac3537886649c12f3ccc5affd1a843fcd39f52e348844618b11be16a81d7a2e94e78bf2858f6708694674041f80a1f0efc1848680c9aae8b6b60de5a621aa7b008ad82eaf7320877f138a2b55b16e88f33db117c0c52dfc7a0efce6434c23eb12bdaef361ab0417573eeecd4f16c29986b12580c3a5369e93f7aaf9c2e4c06203c69fcdb7cc9fcd96c4a064d482228e46603d4901999e589aab5415579af7df64451f0a8260856b3478d1a290b2f7d7a677430c16d57280deecc5259b25dad95cb1fc25554f1c1304f5f46fba7feef15343c3594ab6b8ba773438b2b7cdf388560aac9e000fc594390d35e480936d3f6f5e51ec1b892836b4db5f58b6c7949d830611b86807d9b376659f1d7c0e653a36b497c07a8f8babae3495889ab1a68a49159a47ceb3a4166070b5c325c2a1e0cb5e11245fa333126526e937576c5d4be6225902326408fefe799a811ef06eda089bc43b7e35b52d43b4d2258312e475d030a814e5791f2048ca9c7bf2021b8a83e428ce2fbf3e94f549c943feac4965741e49b9d0d3f5473ae233aec976a8517c7996ae139a531309cec6ef75f65e37a4437eb05a50de2088a7956a7bd1743941475654284e760949a5a6d66f93966804d0fe6b4814125b1d5098586ca32079312caee97dc5e3f9bd8fa9521c3a5da8f3cf36b97a5752e0f3f1ff2d6832a7612da8334fb935e52313f9a5124e3558c332eab0f56fabdb38ac23605815244aeb36eab539e64935aeeea59cffd792bad86d3df0b911aec4ae97326b872f04092aec847b32b88153a9a331e8343f9fe27c4a039e5e8a641d2707d16e6b4534be000b1ff09f6f2af6e02c06ece65fe4c970a3b4f55672d5cd7cf7e44a426594570928f35625ac41fe8ee22c6165bcd64c0ca4e217950d46e40f0de55e61e167281aa76302b4d8416b241eeb4f89f1466c27113e547b8634fc4778d07c894a2c5b313e3d84f67ccd098e4c25ac86d9f03d67816d80b0ffe037788179c79699cedc7baa624515272a63d9b22da4633a207e71d278de429b7cab01d43927ca9f233f4780aa7f2680c475ff43b4ba06329d2f9cbc2595029426f3ec9eb03d8a53e5d97c83bf3fc7cd756365fd36ecab3eb795c61319c4baf5b52551aa4c846c75e6a71fe1ba89cc206d26d8282301e5a8d40417ec4765494fc3d1b47a3b8fcecf2bb59f44b49481ecb362f8f6f670a19336e6c9e3b370beb46fb289b4dc573023ffe546653006e4769a6673454110f096003c094afa08a9b0c5d7f744e9e62b6bd8755e28f44ac07090d86a5eaddbff3719ae7dfaf7b97edbdf55ce7f005a1232cf9b87f3dbb07146f6d4d2f3fee28e1a5025f8289886f3a20a0870eaf70791bde4067b90eca46ecccec60f0954a3fb83e49c0a8a04aec8077c982a374db3ede98c3e40f5ecb66ff574b22ee233765d7fbdd031c3cdedb9585fef41813173df7bb62cdf54baa01dd92e496e05cc4ebd71cf49207b3857b24daf3df6aba50de19952a0a7fac405c5786b96d05380b3059b6f48c6442c7814b5177f328e86a1b3a031f798f7a1ccb95f7840cca9417820da2cd439d58d6aea9100c1b72496f6143e0946adfe6697aca020848b9adf578f9ab58f848efa2ef19aa38eab8ff26c82f8eed645ad19acb51dd1e389daf355100a75c62ffcd6c761b68796e933d5f89b8dcb297b5671412ad5c8b31e2bfd6f166434be6ea5dc1c6001eebdea946a883459c4d2091dc589dcbeff9c8370e38bcea62491bbc22ca126441b2ec05e433a2fbfe7049ff59a3862be1e51713e685c39bebd7ec7182313393fd20dbfd2cdfc378ebfcf0d99f1ddb15e6d5f638283aa400305e2805b26ae1981eb14a16026f7f9e408bc023dcc3352ca551724597dced1bd30d1340735d94e0cde8f9c115055a6fac5c3b07e5dea74b21ca95cd00431a56126c7211df6c440331ce6dc3368caecce73eab8c85f8642b35ec58a136e1b52fdadc22e4019ed4351511294fb8fc858ea06d5f110dabd937383ed99b4d3b0731d7a9e09d350ee82a6930598adf12af00cb9fc5306f7cc0b1cedc4d781047d59b73dce2ad6494cc012a5cf651872183de9b560261d4adf689183c7567a4426d529e7f1c8bd47ed3dc4db0dff5fc50c5bdf26e07210412fee5ab",
      "allowedReleases": [
        "R4"
      ],
      "allowedChannels": [
        "stable",
        "v1"
      ],
      "notBefore": 1700000000,
      "notAfter": 1900000000,
      "revoked": false
    }
  ],
  "registrySigners": [
    {
      "keyId": "7f08cbae0ccd50755e7ec64e395635ca0d51c464246b2ba12f896e3a3f64b9a8",
      "algorithm": "ed25519+ml-dsa-65",
      "publicKeyHex": "f6fc2c2dd32beba1c50792ca173c4a8efeec14cc7bfc1cfa609d044bdb27331e",
      "mlDsa65PublicKeyHex": "298f6806fa66a416b9d45ffd65c5239560da68b4f1b3980be4f18cd52f864cd31a555826874f4f2e3f7919323f666ba1a699c56e292e712d6de2e00f7c49ada2b929c8f75efe500ce59b737e225157d9450b946052d3504327fb25cd612e1d6d5337990bb16431495853d09cedb3372145dd28b0a6e6cec336e82305292bba371f5572179f1f4d31915eb96b0e88686920cf0b0e4b9db4c294d920d25a2f0ec747b1d2dd25a890b75a1811b9aa08eae5c92f7e79a68b553e2b1a1c1c541515db705efc1773b8926e54b08b4cf105bc6fcc7194d26306042feaed6e45951f727a4f846db1e250fb75811eeb856835b222bcd261c55691ec067e26340a0af4ab14bfbb886a464b548c525c1083612a78c579c1173c07eafb09deb74c4c780856c336943aacd3741268d2cc4c01d613b56cb1670ed8895e43c978c221168804b4fbe679c70b29414a4b196a1b8ade24617d445f32a58af425ee3929ad4aebcdf6fe6dbc2d252b757c64b3f50f356ddc731c93ae9c70288653441074e8e4ae6dbb9bfce57dcf5bf7f8b0914e8270fd6d0b2219a70b37d055c795c58d77098cb03faefa4b280e5097b2cb42907dac3537886649c12f3ccc5affd1a843fcd39f52e348844618b11be16a81d7a2e94e78bf2858f6708694674041f80a1f0efc1848680c9aae8b6b60de5a621aa7b008ad82eaf7320877f138a2b55b16e88f33db117c0c52dfc7a0efce6434c23eb12bdaef361ab0417573eeecd4f16c29986b12580c3a5369e93f7aaf9c2e4c06203c69fcdb7cc9fcd96c4a064d482228e46603d4901999e589aab5415579af7df64451f0a8260856b3478d1a290b2f7d7a677430c16d57280deecc5259b25dad95cb1fc25554f1c1304f5f46fba7feef15343c3594ab6b8ba773438b2b7cdf388560aac9e000fc594390d35e480936d3f6f5e51ec1b892836b4db5f58b6c7949d830611b86807d9b376659f1d7c0e653a36b497c07a8f8babae3495889ab1a68a49159a47ceb3a4166070b5c325c2a1e0cb5e11245fa333126526e937576c5d4be6225902326408fefe799a811ef06eda089bc43b7e35b52d43b4d2258312e475d030a814e5791f2048ca9c7bf2021b8a83e428ce2fbf3e94f549c943feac4965741e49b9d0d3f5473ae233aec976a8517c7996ae139a531309cec6ef75f65e37a4437eb05a50de2088a7956a7bd1743941475654284e760949a5a6d66f93966804d0fe6b4814125b1d5098586ca32079312caee97dc5e3f9bd8fa9521c3a5da8f3cf36b97a5752e0f3f1ff2d6832a7612da8334fb935e52313f9a5124e3558c332eab0f56fabdb38ac23605815244aeb36eab539e64935aeeea59cffd792bad86d3df0b911aec4ae97326b872f04092aec847b32b88153a9a331e8343f9fe27c4a039e5e8a641d2707d16e6b4534be000b1ff09f6f2af6e02c06ece65fe4c970a3b4f55672d5cd7cf7e44a426594570928f35625ac41fe8ee22c6165bcd64c0ca4e217950d46e40f0de55e61e167281aa76302b4d8416b241eeb4f89f1466c27113e547b8634fc4778d07c894a2c5b313e3d84f67ccd098e4c25ac86d9f03d67816d80b0ffe037788179c79699cedc7baa624515272a63d9b22da4633a207e71d278de429b7cab01d43927ca9f233f4780aa7f2680c475ff43b4ba06329d2f9cbc2595029426f3ec9eb03d8a53e5d97c83bf3fc7cd756365fd36ecab3eb795c61319c4baf5b52551aa4c846c75e6a71fe1ba89cc206d26d8282301e5a8d40417ec4765494fc3d1b47a3b8fcecf2bb59f44b49481ecb362f8f6f670a19336e6c9e3b370beb46fb289b4dc573023ffe546653006e4769a6673454110f096003c094afa08a9b0c5d7f744e9e62b6bd8755e28f44ac07090d86a5eaddbff3719ae7dfaf7b97edbdf55ce7f005a1232cf9b87f3dbb07146f6d4d2f3fee28e1a5025f8289886f3a20a0870eaf70791bde4067b90eca46ecccec60f0954a3fb83e49c0a8a04aec8077c982a374db3ede98c3e40f5ecb66ff574b22ee233765d7fbdd031c3cdedb9585fef41813173df7bb62cdf54baa01dd92e496e05cc4ebd71cf49207b3857b24daf3df6aba50de19952a0a7fac405c5786b96d05380b3059b6f48c6442c7814b5177f328e86a1b3a031f798f7a1ccb95f7840cca9417820da2cd439d58d6aea9100c1b72496f6143e0946adfe6697aca020848b9adf578f9ab58f848efa2ef19aa38eab8ff26c82f8eed645ad19acb51dd1e389daf355100a75c62ffcd6c761b68796e933d5f89b8dcb297b5671412ad5c8b31e2bfd6f166434be6ea5dc1c6001eebdea946a883459c4d2091dc589dcbeff9c8370e38bcea62491bbc22ca126441b2ec05e433a2fbfe7049ff59a3862be1e51713e685c39bebd7ec7182313393fd20dbfd2cdfc378ebfcf0d99f1ddb15e6d5f638283aa400305e2805b26ae1981eb14a16026f7f9e408bc023dcc3352ca551724597dced1bd30d1340735d94e0cde8f9c115055a6fac5c3b07e5dea74b21ca95cd00431a56126c7211df6c440331ce6dc3368caecce73eab8c85f8642b35ec58a136e1b52fdadc22e4019ed4351511294fb8fc858ea06d5f110dabd937383ed99b4d3b0731d7a9e09d350ee82a6930598adf12af00cb9fc5306f7cc0b1cedc4d781047d59b73dce2ad6494cc012a5cf651872183de9b560261d4adf689183c7567a4426d529e7f1c8bd47ed3dc4db0dff5fc50c5bdf26e07210412fee5ab",
      "allowedReleases": [
        "R4"
      ],
      "allowedChannels": [
        "stable",
        "v1"
      ],
      "notBefore": 1700000000,
      "notAfter": 1900000000,
      "revoked": false
    }
  ],
  "revokedKeyIds": [],
  "sequenceState": {}
});

export const DEFAULT_TRUST_STORE_BYTES = Buffer.from(JSON.stringify(DEFAULT_TRUST_STORE), 'utf8');

export function sha256Hex(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

export function sha256Bytes(buf) {
  return createHash('sha256').update(buf).digest();
}

export function isLowercaseHex(s, expectedBytes = 32) {
  if (typeof s !== 'string' || s.length !== expectedBytes * 2) return false;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (!((c >= 48 && c <= 57) || (c >= 97 && c <= 102))) return false;
  }
  return true;
}

export function buildSigningFrame(role, keyIdBuf32, payloadBuf) {
  if (
    role !== ROLE_DESCRIPTOR &&
    role !== ROLE_LOCK &&
    role !== ROLE_REGISTRY_HEAD &&
    role !== ROLE_REGISTRY_SNAPSHOT
  ) {
    throw new TrustError('UNSUPPORTED_ROLE', `Unsupported role ${role}`);
  }
  const frame = Buffer.allocUnsafe(FRAME_PREFIX.length + 1 + 1 + 32 + 8 + payloadBuf.length);
  let p = 0;
  FRAME_PREFIX.copy(frame, p); p += FRAME_PREFIX.length;
  frame[p++] = 0x00;
  frame[p++] = role;
  keyIdBuf32.copy(frame, p); p += 32;
  frame.writeBigUInt64LE(BigInt(payloadBuf.length), p); p += 8;
  payloadBuf.copy(frame, p);
  return frame;
}

export class TrustError extends Error {
  constructor(code, message) {
    super(`[${code}] ${message}`);
    this.code = code;
  }
}

/**
 * Strict JSON validator rejecting UTF-8 BOM, duplicate object keys at any depth,
 * floats/exponents, negative integers, integers > 2^53-1, and trailing bytes.
 */
export function validateStrictJson(buf, maxBytes, unsignedIntsOnly = true) {
  if (!buf || buf.length === 0) throw new TrustError('EMPTY_JSON', 'Empty JSON payload');
  if (buf.length > maxBytes) {
    throw new TrustError('OVERSIZE_JSON', `Payload ${buf.length} > max ${maxBytes}`);
  }
  if (buf.length >= 3 && buf[0] === 0xef && buf[1] === 0xbb && buf[2] === 0xbf) {
    throw new TrustError('BOM_FORBIDDEN', 'UTF-8 BOM is forbidden');
  }
  const text = new TextDecoder('utf-8', { fatal: true }).decode(buf);
  const bytes = Buffer.from(text, 'utf8');
  let pos = 0;
  const skipWs = () => {
    while (pos < bytes.length && (bytes[pos] === 32 || bytes[pos] === 9 || bytes[pos] === 13 || bytes[pos] === 10)) {
      pos++;
    }
  };
  const parseStr = () => {
    const start = pos;
    pos++; // '"'
    let escaped = false;
    while (pos < bytes.length) {
      const b = bytes[pos];
      if (b === 34) {
        const end = pos++;
        if (!escaped) return bytes.subarray(start + 1, end).toString('utf8');
        return JSON.parse(bytes.subarray(start, end + 1).toString('utf8'));
      }
      if (b === 92) {
        escaped = true;
        pos++;
        if (pos >= bytes.length) throw new TrustError('UNEXPECTED_EOF', 'Truncated escape');
        const e = bytes[pos];
        if (e === 117) pos += 5;
        else pos += 1;
      } else if (b < 0x20) {
        throw new TrustError('CONTROL_CHAR', 'Control character in JSON string');
      } else {
        pos++;
      }
    }
    throw new TrustError('UNEXPECTED_EOF', 'Unterminated string');
  };
  const parseNum = () => {
    const start = pos;
    if (bytes[pos] === 45) {
      if (unsignedIntsOnly) throw new TrustError('NEGATIVE_NUMBER', 'Negative number forbidden');
      pos++;
    }
    if (bytes[pos] === 48) {
      pos++;
      if (bytes[pos] >= 48 && bytes[pos] <= 57) throw new TrustError('LEADING_ZERO', 'Leading zero');
    } else if (bytes[pos] >= 49 && bytes[pos] <= 57) {
      while (bytes[pos] >= 48 && bytes[pos] <= 57) pos++;
    } else {
      throw new TrustError('INVALID_NUMBER', 'Invalid number');
    }
    if (bytes[pos] === 46 || bytes[pos] === 101 || bytes[pos] === 69) {
      if (unsignedIntsOnly) throw new TrustError('FLOAT_FORBIDDEN', 'Float/exponent forbidden');
    }
    if (unsignedIntsOnly) {
      const n = Number(bytes.subarray(start, pos).toString('ascii'));
      if (!Number.isSafeInteger(n) || n > MAX_JS_SAFE_INT) {
        throw new TrustError('INTEGER_RANGE', 'Integer exceeds 2^53-1');
      }
    }
  };
  const parseVal = (depth) => {
    if (depth > 64) throw new TrustError('MAX_DEPTH', 'Max JSON nesting depth exceeded');
    skipWs();
    const b = bytes[pos];
    if (b === 123) {
      pos++;
      skipWs();
      if (bytes[pos] === 125) { pos++; return; }
      const seen = new Set();
      while (true) {
        skipWs();
        if (bytes[pos] !== 34) throw new TrustError('SYNTAX_ERROR', 'Expected object key');
        const k = parseStr();
        if (seen.has(k)) throw new TrustError('DUPLICATE_KEY', `Duplicate JSON key '${k}'`);
        seen.add(k);
        skipWs();
        if (bytes[pos] !== 58) throw new TrustError('SYNTAX_ERROR', 'Expected ":"');
        pos++;
        parseVal(depth + 1);
        skipWs();
        if (bytes[pos] === 44) { pos++; continue; }
        if (bytes[pos] === 125) { pos++; return; }
        throw new TrustError('SYNTAX_ERROR', 'Expected "," or "}"');
      }
    } else if (b === 91) {
      pos++;
      skipWs();
      if (bytes[pos] === 93) { pos++; return; }
      while (true) {
        parseVal(depth + 1);
        skipWs();
        if (bytes[pos] === 44) { pos++; continue; }
        if (bytes[pos] === 93) { pos++; return; }
        throw new TrustError('SYNTAX_ERROR', 'Expected "," or "]"');
      }
    } else if (b === 34) {
      parseStr();
    } else if (b === 116 && bytes.subarray(pos, pos + 4).toString('ascii') === 'true') {
      pos += 4;
    } else if (b === 102 && bytes.subarray(pos, pos + 5).toString('ascii') === 'false') {
      pos += 5;
    } else if (b === 110 && bytes.subarray(pos, pos + 4).toString('ascii') === 'null') {
      pos += 4;
    } else if (b === 45 || (b >= 48 && b <= 57)) {
      parseNum();
    } else {
      throw new TrustError('SYNTAX_ERROR', `Unexpected byte 0x${b?.toString(16)} at ${pos}`);
    }
  };
  skipWs();
  parseVal(0);
  skipWs();
  if (pos !== bytes.length) {
    throw new TrustError('TRAILING_DATA', `Trailing data at byte ${pos}`);
  }
  return JSON.parse(text);
}

function patternMatches(allowed, value) {
  return (allowed || []).some((pat) => {
    if (pat === '*') return true;
    if (pat.endsWith('*')) return value.startsWith(pat.slice(0, -1));
    return pat === value;
  });
}

function verifyEd25519Detached(pubHex, role, payloadBuf, sigBuf) {
  if (!Buffer.isBuffer(sigBuf)) sigBuf = Buffer.from(sigBuf);
  if (!Buffer.isBuffer(payloadBuf)) payloadBuf = Buffer.from(payloadBuf);
  if (sigBuf.length !== SIG_LEN) {
    throw new TrustError('INVALID_SIG_LENGTH', `Expected ${SIG_LEN}-byte .sig, got ${sigBuf.length}`);
  }
  const rawPub = Buffer.from(pubHex, 'hex');
  const expectedKeyId = sha256Bytes(rawPub);
  const sigKeyId = sigBuf.subarray(0, 32);
  if (!expectedKeyId.equals(sigKeyId)) {
    throw new TrustError('KEY_ID_MISMATCH', 'Signature keyID does not match SHA-256(pubkey)');
  }
  const frame = buildSigningFrame(role, sigKeyId, payloadBuf);
  const pubKey = createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, rawPub]),
    format: 'der',
    type: 'spki',
  });
  const ok = ed25519Verify(null, frame, pubKey, sigBuf.subarray(32, 96));
  if (!ok) {
    throw new TrustError('SIGNATURE_INVALID', 'Ed25519 signature verification failed');
  }
  return sigKeyId.toString('hex');
}

export function verifyLock(lockBuf, lockSigBuf, trustStore, opts = {}) {
  if (trustStore.schema !== 'fhir-trust-store/1') {
    throw new TrustError('TRUST_STORE_SCHEMA', `Bad trust store schema: ${trustStore.schema}`);
  }
  if (lockSigBuf.length !== SIG_LEN) {
    throw new TrustError('INVALID_SIG_LENGTH', `Expected 96-byte lock .sig`);
  }
  const keyIdHex = Buffer.from(lockSigBuf).subarray(0, 32).toString('hex');
  if ((trustStore.revokedKeyIds || []).includes(keyIdHex)) {
    throw new TrustError('KEY_REVOKED', `Composer key ${keyIdHex} is revoked`);
  }
  const composer = (trustStore.composers || []).find((c) => c.keyId === keyIdHex);
  if (!composer || composer.revoked) {
    throw new TrustError('UNTRUSTED_COMPOSER', `Untrusted or revoked composer key ${keyIdHex}`);
  }
  verifyEd25519Detached(composer.publicKeyHex, ROLE_LOCK, lockBuf, lockSigBuf);

  const lock = validateStrictJson(lockBuf, MAX_LOCK_BYTES, true);
  if (lock.schema !== 'fhir-composite/1' || lock.abi !== 2) {
    throw new TrustError('LOCK_SCHEMA', `Expected fhir-composite/1 abi=2`);
  }
  if (!isLowercaseHex(lock.engineSha, 32)) {
    throw new TrustError('INVALID_DIGEST', `Invalid lock engineSha`);
  }
  if (opts.checkEngineSha !== false && trustStore.pinnedEngineSha && lock.engineSha !== trustStore.pinnedEngineSha) {
    throw new TrustError(
      'ENGINE_SHA_MISMATCH',
      `Lock engineSha ${lock.engineSha} != pinned ${trustStore.pinnedEngineSha}`
    );
  }
  if (!patternMatches(composer.allowedReleases, lock.release)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Composer not allowed for release ${lock.release}`);
  }
  if (!patternMatches(composer.allowedChannels, lock.channel)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Composer not allowed for channel ${lock.channel}`);
  }
  if (opts.nowEpoch != null) {
    if (opts.nowEpoch < lock.issuedAt || opts.nowEpoch > lock.expiresAt) {
      throw new TrustError('EXPIRED', `Lock validity window [${lock.issuedAt}, ${lock.expiresAt}] excludes ${opts.nowEpoch}`);
    }
  }
  return { lock, lockSha: sha256Hex(lockBuf), composerKeyId: keyIdHex };
}

export function verifyDescriptor(descBuf, descSigBuf, expectedSha, expectedSignerKeyId, trustStore, opts = {}) {
  const actualSha = sha256Hex(descBuf);
  if (expectedSha && actualSha !== expectedSha) {
    throw new TrustError('DESCRIPTOR_SHA_MISMATCH', `Descriptor SHA ${actualSha} != ${expectedSha}`);
  }
  if (descSigBuf.length !== SIG_LEN) {
    throw new TrustError('INVALID_SIG_LENGTH', `Expected 96-byte descriptor .sig`);
  }
  const keyIdHex = Buffer.from(descSigBuf).subarray(0, 32).toString('hex');
  if (expectedSignerKeyId && keyIdHex !== expectedSignerKeyId) {
    throw new TrustError('SIGNER_KEY_MISMATCH', `Descriptor signer ${keyIdHex} != ${expectedSignerKeyId}`);
  }
  if ((trustStore.revokedKeyIds || []).includes(keyIdHex)) {
    throw new TrustError('KEY_REVOKED', `Leaf signer key ${keyIdHex} is revoked`);
  }
  const signer = (trustStore.leafSigners || []).find((s) => s.keyId === keyIdHex);
  if (!signer || signer.revoked) {
    throw new TrustError('UNTRUSTED_LEAF_SIGNER', `Untrusted leaf signer ${keyIdHex}`);
  }
  verifyEd25519Detached(signer.publicKeyHex, ROLE_DESCRIPTOR, descBuf, descSigBuf);

  const desc = validateStrictJson(descBuf, MAX_DESCRIPTOR_BYTES, true);
  if (desc.schema !== 'fhir-leaf-descriptor/1') {
    throw new TrustError('DESCRIPTOR_SCHEMA', `Unexpected descriptor schema ${desc.schema}`);
  }
  if (!patternMatches(signer.allowedFormats, desc.format)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for format ${desc.format}`);
  }
  if (!patternMatches(signer.allowedRights, desc.rights)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for rights ${desc.rights}`);
  }
  if (desc.format === 'fhir-pkg-leaf/v1' && !patternMatches(signer.allowedIds, desc.identity[0])) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for package ${desc.identity[0]}`);
  }
  if (desc.format === 'tx-terminology/1' && !patternMatches(signer.allowedSystems, desc.identity[0])) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for system ${desc.identity[0]}`);
  }
  if (opts.b3treeBuf && desc.merkle) {
    verifyB3Tree(opts.b3treeBuf, desc.bytes, desc.merkle.chunkBytes, desc.merkle.root);
  }
  return { desc, descriptorSha: actualSha, signerKeyId: keyIdHex };
}
