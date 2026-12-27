// Two tasks that an AI agent did with Netrai 0.2.1 on 27 December 2026, choosing each step from the reply before it.
//   say   what the agent sent         got  Netrai's reply, shortened
//   ms    from command to reply       tag  the number of the control
//   hold  seconds shown on the page   url  the address, where it changes; look: the page stays as it is
const TASKS = [
  {
    id: 'order', name: 'Place an order', task: 'Buy the backpack and make sure the order went through.',
    answer: 'Done. The backpack is ordered for $32.39 in total, and the store says “Thank you for your order!”',
    steps: [
      { say: 'open saucedemo.com', got: '[1 textbox "Username"]\n[2 password "Password"]\n[3 button "Login"]', ms: 769, hold: 1.8, url: 'saucedemo.com' },
      { say: 'fill 1 "standard_user"', got: '+ [1 textbox "Username" = "standard_user"]', ms: 4, hold: 1.1, tag: 1 },
      { say: 'fill 2 "secret_sauce"', got: '+ [2 password "Password" = (filled)]', ms: 3, hold: 1, tag: 2 },
      { say: 'click 3', got: 'url is now saucedemo.com/inventory.html\n[8 button "…Sauce Labs Backpack"] $29.99\n[9 button "Add to cart"]', ms: 45, hold: 1.9, tag: 3, url: 'saucedemo.com/inventory.html' },
      { say: 'click 9', got: '- [5 button "Cart, empty"]\n+ [5 button "Cart, 1 items"]', ms: 7, hold: 1.6, tag: 9 },
      { say: 'click 5', got: 'url is now saucedemo.com/cart.html\n[34 button "Checkout"]', ms: 17, hold: 1.8, tag: 5, url: 'saucedemo.com/cart.html' },
      { say: 'click 34', got: 'url is now saucedemo.com/checkout-step-one.html\n[40 textbox "First Name"]', ms: 17, hold: 1.8, tag: 34, url: 'saucedemo.com/checkout-step-one.html' },
      { say: 'fill 40 "Asha"', got: '+ [40 textbox "First Name" = "Asha"]', ms: 6, hold: 1, tag: 40 },
      { say: 'fill 41 "Rao"', got: '+ [41 textbox "Last Name" = "Rao"]', ms: 5, hold: .8, tag: 41 },
      { say: 'fill 42 "560001"', got: '+ [42 textbox "Zip/Postal Code" = "560001"]', ms: 5, hold: .9, tag: 42 },
      { say: 'click 44', got: 'url is now saucedemo.com/checkout-step-two.html\nTotal: $32.39\n[52 button "Finish"]', ms: 274, hold: 1.8, tag: 44, url: 'saucedemo.com/checkout-step-two.html' },
      { say: 'click 52', got: 'url is now saucedemo.com/checkout-complete.html\n## Thank you for your order!', ms: 13, hold: 1.8, tag: 52, url: 'saucedemo.com/checkout-complete.html' },
      { say: 'prove "Thank you for your order!"', got: '"verdict": "visible"', ms: 358, hold: 1.8, look: 'good' },
    ],
  },
  {
    id: 'fact', name: 'Check a fact', task: 'What share of the browser market does Chrome have? Check it before you answer.',
    answer: 'About 69%. I would have said 65%, but Wikipedia now says 69%.',
    steps: [
      { say: 'open en.wikipedia.org/wiki/Special:Search', got: '[21 textbox "Search Wikipedia"]', ms: 1443, hold: 2, url: 'en.wikipedia.org/wiki/Special:Search' },
      { say: 'fill 21 "web browser"', got: '+ [21 textbox "Search Wikipedia" = "web browser"]', ms: 143, hold: 1.5, tag: 21 },
      { say: 'press Enter', got: 'page: web browser - Search results\n[30 link "Web browser"]', ms: 1092, hold: 2, tag: 21, url: 'en.wikipedia.org/w/index.php?search=web+browser' },
      { say: 'click 30', got: 'page: Web browser - Wikipedia\n[60 link "Google Chrome"] (~69% [61 link "market share"])', ms: 564, hold: 2.2, tag: 30, url: 'en.wikipedia.org/wiki/Web_browser' },
      { say: 'prove "Google Chrome (~65% market share)"', got: '"verdict": "altered"\n"differences": ["(~65% -> (~69%"]', ms: 707, hold: 3, look: 'bad' },
      { say: 'prove "Google Chrome (~69% market share)"', got: '"verdict": "visible"', ms: 217, hold: 2.2, look: 'good' },
    ],
  },
];
