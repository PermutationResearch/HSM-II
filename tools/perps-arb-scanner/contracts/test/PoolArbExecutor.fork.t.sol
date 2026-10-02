// SPDX-License-Identifier: UNLICENSED
pragma solidity 0.8.30;

import {Test} from "forge-std/Test.sol";
import {
    PoolArbExecutor,
    PoolKey,
    SwapParams,
    IPoolManager,
    IUniswapV3Pool,
    IERC20Minimal
} from "../src/PoolArbExecutor.sol";

/// Fork tests against live Robinhood Chain (4663) pools. They need
/// `RH_RPC_URL` (e.g. https://rpc.mainnet.chain.robinhood.com) and are skipped
/// without it. The public RPC keeps only recent state, so forks use `latest`.
///
/// Each success test first creates a price dislocation by trading against one
/// pool, then checks that the executor captures it with zero starting
/// inventory, and that the reverse route reverts instead of losing money.
contract PoolArbExecutorForkTest is Test {
    address constant USDG = 0x5fc5360D0400a0Fd4f2af552ADD042D716F1d168;
    address constant AAPL = 0xaF3D76f1834A1d425780943C99Ea8A608f8a93f9;
    IPoolManager constant MANAGER = IPoolManager(0x8366a39CC670B4001A1121B8F6A443A643e40951);
    /// Uniswap v3 AAPL/USDG 0.05% pool.
    address constant V3_POOL = 0xAae0d815EE56e4092a5E5C2911E676Fea50B2d6D;
    uint160 constant MIN_LIMIT = 4295128739 + 1;
    uint160 constant MAX_LIMIT = 1461446703485210103287273052203988822378723970342 - 1;
    uint256 constant ONE_AAPL = 1e18;

    PoolArbExecutor executor;

    function setUp() public {
        string memory rpc = vm.envOr("RH_RPC_URL", string(""));
        if (bytes(rpc).length == 0) {
            vm.skip(true);
            return;
        }
        vm.createSelectFork(rpc);
        executor = new PoolArbExecutor(address(this), MANAGER);
    }

    // ---- pools -------------------------------------------------------------

    /// AAPL/USDG 0.30% v4 pool, no hooks (poolId 0xc748…8fdb).
    function mainV4() internal pure returns (PoolKey memory) {
        return PoolKey(USDG, AAPL, 3000, 60, address(0));
    }

    /// AAPL/USDG dynamic-fee v4 pool with a hook (poolId 0xa234…0147).
    function hookedV4() internal pure returns (PoolKey memory) {
        return PoolKey(USDG, AAPL, 0x800000, 10, 0x70a9A88402989226847Ec122043CE5e7FF462080);
    }

    function v4Leg(PoolKey memory key) internal pure returns (PoolArbExecutor.Leg memory) {
        return PoolArbExecutor.Leg(true, address(0), key);
    }

    function v3Leg() internal pure returns (PoolArbExecutor.Leg memory) {
        return PoolArbExecutor.Leg(false, V3_POOL, PoolKey(address(0), address(0), 0, 0, address(0)));
    }

    function route(PoolArbExecutor.Leg memory buy, PoolArbExecutor.Leg memory sell)
        internal
        view
        returns (PoolArbExecutor.Route memory)
    {
        return PoolArbExecutor.Route(USDG, AAPL, ONE_AAPL, buy, sell, 0, block.timestamp + 5);
    }

    // ---- dislocation helpers (this contract trades as an ordinary swapper) ----

    function fundUsdg(uint256 amount) internal {
        deal(USDG, address(this), amount);
        assertEq(IERC20Minimal(USDG).balanceOf(address(this)), amount, "deal could not fund USDG");
    }

    /// Buys AAPL with `usdgIn` on the v3 pool, raising its AAPL price.
    function pushV3PriceUp(uint256 usdgIn) internal {
        fundUsdg(usdgIn);
        // USDG (0x5fc5…) sorts below AAPL (0xaF3D…), so USDG is token0: buying AAPL is 0 -> 1.
        IUniswapV3Pool(V3_POOL).swap(address(this), true, int256(usdgIn), MIN_LIMIT, abi.encode(USDG));
    }

    /// Buys AAPL with `usdgIn` on a v4 pool, raising its AAPL price.
    function pushV4PriceUp(PoolKey memory key, uint256 usdgIn) internal {
        fundUsdg(usdgIn);
        // USDG is currency0 in these keys; buying AAPL is 0 -> 1, exact input.
        MANAGER.unlock(abi.encode(key, true, -int256(usdgIn)));
    }

    function uniswapV3SwapCallback(int256 amount0Delta, int256 amount1Delta, bytes calldata data) external {
        require(msg.sender == V3_POOL, "only the v3 pool");
        address tokenIn = abi.decode(data, (address));
        uint256 owed = uint256(amount0Delta > 0 ? amount0Delta : amount1Delta);
        IERC20Minimal(tokenIn).transfer(msg.sender, owed);
    }

    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        require(msg.sender == address(MANAGER), "only the manager");
        (PoolKey memory key, bool zeroForOne, int256 amountSpecified) = abi.decode(data, (PoolKey, bool, int256));
        int256 delta = MANAGER.swap(
            key, SwapParams(zeroForOne, amountSpecified, zeroForOne ? MIN_LIMIT : MAX_LIMIT), ""
        );
        settleOrTake(key.currency0, int128(delta >> 128));
        settleOrTake(key.currency1, int128(delta));
        return "";
    }

    function settleOrTake(address currency, int128 amount) internal {
        if (amount < 0) {
            MANAGER.sync(currency);
            IERC20Minimal(currency).transfer(address(MANAGER), uint256(int256(-amount)));
            MANAGER.settle();
        } else if (amount > 0) {
            MANAGER.take(currency, address(this), uint256(int256(amount)));
        }
    }

    function assertCaptured(uint256 profit) internal view {
        assertGt(profit, 0, "route should be profitable after the dislocation");
        assertEq(IERC20Minimal(USDG).balanceOf(address(executor)), profit, "profit stays in the executor as USDG");
        assertEq(IERC20Minimal(AAPL).balanceOf(address(executor)), 0, "no token inventory left behind");
    }

    // ---- success paths: one per settlement shape ------------------------------

    function test_v4Buy_v3Sell_capturesDislocationWithoutInventory() public {
        pushV3PriceUp(60_000e6);
        uint256 profit = executor.execute(route(v4Leg(mainV4()), v3Leg()));
        assertCaptured(profit);
        emit log_named_decimal_uint("profit USDG (1 AAPL)", profit, 6);

        vm.expectRevert(PoolArbExecutor.Unprofitable.selector);
        executor.execute(route(v3Leg(), v4Leg(mainV4())));
    }

    function test_v3Buy_v4Sell_capturesDislocationWithoutInventory() public {
        pushV4PriceUp(mainV4(), 60_000e6);
        uint256 profit = executor.execute(route(v3Leg(), v4Leg(mainV4())));
        assertCaptured(profit);
        emit log_named_decimal_uint("profit USDG (1 AAPL)", profit, 6);

        vm.expectRevert(PoolArbExecutor.Unprofitable.selector);
        executor.execute(route(v4Leg(mainV4()), v3Leg()));
    }

    function test_v4Buy_v4Sell_capturesDislocationThroughHookedPool() public {
        pushV4PriceUp(mainV4(), 60_000e6);
        uint256 profit = executor.execute(route(v4Leg(hookedV4()), v4Leg(mainV4())));
        assertCaptured(profit);
        emit log_named_decimal_uint("profit USDG (1 AAPL)", profit, 6);

        vm.expectRevert(PoolArbExecutor.Unprofitable.selector);
        executor.execute(route(v4Leg(mainV4()), v4Leg(hookedV4())));
    }

    // ---- guards --------------------------------------------------------------

    function test_minProfitAboveEdgeReverts() public {
        pushV3PriceUp(60_000e6);
        PoolArbExecutor.Route memory r = route(v4Leg(mainV4()), v3Leg());
        r.minProfit = 1_000_000e6;
        vm.expectPartialRevert(PoolArbExecutor.InsufficientProfit.selector);
        executor.execute(r);
    }

    function test_onlyOwnerCanExecuteOrSweep() public {
        PoolArbExecutor.Route memory r = route(v4Leg(mainV4()), v3Leg());
        vm.startPrank(address(0xBEEF));
        vm.expectRevert(PoolArbExecutor.NotOwner.selector);
        executor.execute(r);
        vm.expectRevert(PoolArbExecutor.NotOwner.selector);
        executor.sweep(USDG, address(0xBEEF), 1);
        vm.stopPrank();
    }

    function test_staleRouteReverts() public {
        PoolArbExecutor.Route memory r = route(v4Leg(mainV4()), v3Leg());
        r.deadline = block.timestamp - 1;
        vm.expectRevert(PoolArbExecutor.Expired.selector);
        executor.execute(r);
    }

    function test_v3OnlyRouteIsRejected() public {
        vm.expectRevert(PoolArbExecutor.UnsupportedRoute.selector);
        executor.execute(route(v3Leg(), v3Leg()));
    }

    function test_callbacksRejectStrangers() public {
        vm.expectRevert(PoolArbExecutor.NotPoolManager.selector);
        executor.unlockCallback("");
        vm.expectRevert(PoolArbExecutor.UnexpectedCallback.selector);
        executor.uniswapV3SwapCallback(1, 0, abi.encode(USDG));
    }
}
