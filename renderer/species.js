// Available pets. Shared by the main process (menus) and the renderers.
(function (root) {
  const SPECIES = [
    { id: 'cat', name: 'Giggles Cat', blurb: 'The original giggler' },
    { id: 'cyborgai', name: 'Cyborg AI', blurb: 'Official Cyborg ERP bot' },
    { id: 'robot', name: 'Cyborg Bot', blurb: 'Cyborg ERP edition' },
    { id: 'bunny', name: 'Bunny', blurb: 'Hops when happy' },
    { id: 'panda', name: 'Panda', blurb: 'Chill & cuddly' },
    { id: 'dino', name: 'Dino', blurb: 'Tiny but fierce' },
    { id: 'fox', name: 'Fox', blurb: 'Clever & quick' },
    { id: 'koala', name: 'Koala', blurb: 'Sleepy hugger' },
    { id: 'puppy', name: 'Puppy', blurb: 'Floppy-eared best friend' },
    { id: 'penguin', name: 'Penguin', blurb: 'Waddles with style' },
    { id: 'frog', name: 'Froggy', blurb: 'Ribbit-sized joy' },
    { id: 'unicorn', name: 'Unicorn', blurb: 'Pure sparkle magic' },
  ];
  if (typeof module !== 'undefined' && module.exports) module.exports = SPECIES;
  else root.PET_SPECIES = SPECIES;
})(typeof window !== 'undefined' ? window : globalThis);
