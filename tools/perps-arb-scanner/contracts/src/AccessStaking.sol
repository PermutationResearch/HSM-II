// SPDX-License-Identifier: UNLICENSED
pragma solidity 0.8.30;

interface IERC20Like {
    function balanceOf(address account) external view returns (uint256);
    function transfer(address to, uint256 amount) external returns (bool);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
}

/// @notice Stake the access token to hold API/MCP access, and share the data
/// revenue paid into this contract.
///
/// - Active stake (`stakeOf`) is what the API reads to pick an access tier.
/// - `requestUnstake` removes stake at once: it stops counting for access and
///   stops earning in the same call. The tokens can be withdrawn after
///   `cooldown` seconds, so one balance cannot be cycled between wallets fast.
/// - Revenue paid in with `notifyRevenue` (anyone may pay; the treasury multisig
///   in practice) is streamed to active stake over `period` seconds, added to
///   whatever is still streaming. Streaming means staking just before a payment
///   and leaving just after earns only the seconds actually staked. Revenue that
///   streams while nothing is staked is carried into the next payment, not lost.
/// - There is no owner, no pause and no upgrade path: nobody can move stakers'
///   tokens or revenue. Parameters are fixed at deployment.
contract AccessStaking {
    error ZeroAmount();
    error SameToken();
    error ZeroPeriod();
    error InsufficientStake(uint256 requested, uint256 staked);
    error CooldownActive(uint64 unlockAt);
    error NothingPending();
    error TransferFailed();
    error Reentrancy();

    event Staked(address indexed account, uint256 amount);
    event UnstakeRequested(address indexed account, uint256 amount, uint64 unlockAt);
    event UnstakeCancelled(address indexed account, uint256 amount);
    event Withdrawn(address indexed account, uint256 amount);
    event RevenueNotified(address indexed from, uint256 amount, uint256 rate, uint64 periodFinish);
    event Claimed(address indexed account, uint256 amount);

    /// Rates and per-share values carry 36 extra decimals, so a 6-decimal revenue
    /// token streamed over an 18-decimal stake does not round to zero.
    uint256 internal constant PRECISION = 1e36;

    IERC20Like public immutable stakeToken;
    IERC20Like public immutable revenueToken;
    uint64 public immutable cooldown;
    uint64 public immutable period;

    uint256 public totalStaked;
    /// Revenue per second, scaled by PRECISION.
    uint256 public rewardRate;
    uint64 public periodFinish;
    uint64 public lastUpdate;
    /// Revenue per staked unit, scaled by PRECISION.
    uint256 public accRevenuePerShare;
    /// Revenue streamed while nothing was staked (scaled); re-streamed on the next notify.
    uint256 internal carriedScaled;

    mapping(address => uint256) public stakeOf;
    mapping(address => uint256) internal paidPerShare;
    mapping(address => uint256) internal owed;

    struct PendingUnstake {
        uint256 amount;
        uint64 unlockAt;
    }

    mapping(address => PendingUnstake) public pendingUnstake;

    bool transient locked;

    modifier nonReentrant() {
        if (locked) revert Reentrancy();
        locked = true;
        _;
        locked = false;
    }

    /// Brings the shared accumulator and `account`'s owed revenue up to now.
    modifier accrue(address account) {
        _updatePool();
        if (account != address(0)) {
            owed[account] += stakeOf[account] * (accRevenuePerShare - paidPerShare[account]) / PRECISION;
            paidPerShare[account] = accRevenuePerShare;
        }
        _;
    }

    constructor(IERC20Like stakeToken_, IERC20Like revenueToken_, uint64 cooldown_, uint64 period_) {
        if (address(stakeToken_) == address(revenueToken_)) revert SameToken();
        if (period_ == 0) revert ZeroPeriod();
        stakeToken = stakeToken_;
        revenueToken = revenueToken_;
        cooldown = cooldown_;
        period = period_;
        lastUpdate = uint64(block.timestamp);
    }

    /// Revenue the account can claim now.
    function claimable(address account) external view returns (uint256) {
        (uint256 acc,) = _poolAt(uint64(block.timestamp));
        return owed[account] + stakeOf[account] * (acc - paidPerShare[account]) / PRECISION;
    }

    function stake(uint256 amount) external nonReentrant accrue(msg.sender) {
        if (amount == 0) revert ZeroAmount();
        uint256 received = _pull(stakeToken, amount);
        stakeOf[msg.sender] += received;
        totalStaked += received;
        emit Staked(msg.sender, received);
    }

    function requestUnstake(uint256 amount) external nonReentrant accrue(msg.sender) {
        if (amount == 0) revert ZeroAmount();
        uint256 staked = stakeOf[msg.sender];
        if (amount > staked) revert InsufficientStake(amount, staked);
        stakeOf[msg.sender] = staked - amount;
        totalStaked -= amount;
        PendingUnstake storage pending = pendingUnstake[msg.sender];
        pending.amount += amount;
        // Each request restarts the cooldown for everything pending.
        pending.unlockAt = uint64(block.timestamp) + cooldown;
        emit UnstakeRequested(msg.sender, amount, pending.unlockAt);
    }

    /// Puts everything pending back into active stake.
    function cancelUnstake() external nonReentrant accrue(msg.sender) {
        uint256 amount = pendingUnstake[msg.sender].amount;
        if (amount == 0) revert NothingPending();
        delete pendingUnstake[msg.sender];
        stakeOf[msg.sender] += amount;
        totalStaked += amount;
        emit UnstakeCancelled(msg.sender, amount);
    }

    function withdraw() external nonReentrant {
        PendingUnstake memory pending = pendingUnstake[msg.sender];
        if (pending.amount == 0) revert NothingPending();
        if (block.timestamp < pending.unlockAt) revert CooldownActive(pending.unlockAt);
        delete pendingUnstake[msg.sender];
        _push(stakeToken, msg.sender, pending.amount);
        emit Withdrawn(msg.sender, pending.amount);
    }

    /// Pays revenue in (the caller must have approved `amount`) and restreams
    /// it, plus anything still streaming or carried, over the next `period`.
    function notifyRevenue(uint256 amount) external nonReentrant accrue(address(0)) {
        if (amount == 0) revert ZeroAmount();
        uint256 received = _pull(revenueToken, amount);
        uint256 remaining = block.timestamp < periodFinish ? (periodFinish - block.timestamp) * rewardRate : 0;
        rewardRate = (received * PRECISION + remaining + carriedScaled) / period;
        carriedScaled = 0;
        periodFinish = uint64(block.timestamp) + period;
        lastUpdate = uint64(block.timestamp);
        emit RevenueNotified(msg.sender, received, rewardRate, periodFinish);
    }

    function claim() external nonReentrant accrue(msg.sender) returns (uint256 amount) {
        amount = owed[msg.sender];
        if (amount == 0) return 0;
        owed[msg.sender] = 0;
        _push(revenueToken, msg.sender, amount);
        emit Claimed(msg.sender, amount);
    }

    function _updatePool() private {
        uint64 now_ = uint64(block.timestamp);
        (uint256 acc, uint256 carried) = _poolAt(now_);
        accRevenuePerShare = acc;
        carriedScaled = carried;
        lastUpdate = now_;
    }

    /// The accumulator and carried revenue as of `time`, without writing.
    function _poolAt(uint64 time) private view returns (uint256 acc, uint256 carried) {
        acc = accRevenuePerShare;
        carried = carriedScaled;
        uint64 end = time < periodFinish ? time : periodFinish;
        if (end <= lastUpdate) return (acc, carried);
        uint256 streamed = rewardRate * (end - lastUpdate);
        if (totalStaked == 0) carried += streamed;
        else acc += streamed / totalStaked;
    }

    /// Pulls `amount` and returns what actually arrived (fee-on-transfer safe).
    function _pull(IERC20Like token, uint256 amount) private returns (uint256 received) {
        uint256 before = token.balanceOf(address(this));
        (bool ok, bytes memory result) = address(token)
            .call(abi.encodeWithSelector(IERC20Like.transferFrom.selector, msg.sender, address(this), amount));
        if (!ok || (result.length != 0 && !abi.decode(result, (bool)))) revert TransferFailed();
        received = token.balanceOf(address(this)) - before;
        if (received == 0) revert ZeroAmount();
    }

    function _push(IERC20Like token, address to, uint256 amount) private {
        (bool ok, bytes memory result) =
            address(token).call(abi.encodeWithSelector(IERC20Like.transfer.selector, to, amount));
        if (!ok || (result.length != 0 && !abi.decode(result, (bool)))) revert TransferFailed();
    }
}
